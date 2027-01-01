package com.aetherpanel.community;

import java.io.IOException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * One join attempt with three transports, tried in order:
 * <ol>
 *   <li>direct WebRTC (with TURN when configured), given a grace period to
 *       connect on its own;</li>
 *   <li>the e4mc relay: the host panel tunnels the server through the public
 *       e4mc relay network and hands this player the assigned domain;</li>
 *   <li>the relay-carried byte stream over the Nostr relays, kept as the
 *       last resort while it is still the only path that needs nothing but
 *       the relays discovery already proved reachable.</li>
 * </ol>
 * Whichever leg connects first carries the game. When a fallback leg wins,
 * the WebRTC leg is kept alive in the background: when it connects, its voice
 * channel opens and voice works even though the game rides the fallback.
 * Signals are forwarded to every leg; each leg only accepts its own session.
 */
final class FallbackJoinConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(FallbackJoinConnection.class);
    /** Grace period for the direct leg before the e4mc relay leg also starts.
     *  Long enough that a TURN-relayed direct path (the reliable one, and the
     *  only one that can carry voice) wins whenever it exists; short enough
     *  that a doomed direct attempt does not stall the join for half a
     *  minute. The relay-stream leg only starts if the e4mc leg fails. */
    private static final long DIRECT_GRACE_MS = 15_000;
    /** How long the e4mc leg may stay unanswered before the stream leg starts. */
    private static final long E4MC_ANSWER_TIMEOUT_MS = 25_000;
    /** How long the relay stream may stay unanswered before the join fails clearly. */
    private static final long STREAM_ANSWER_TIMEOUT_MS = 20_000;
    /** Window after the direct leg connects in which game bytes must actually
     *  flow for that leg to win. A leg whose path dies mid-login otherwise
     *  hangs the game client until its own timeout and the fallbacks never
     *  get their chance; a silent leg starts the e4mc leg immediately. */
    private static final long DIRECT_FLOW_CHECK_MS = 10_000;

    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final CommunityServer server;
    private final Consumer<Throwable> errorListener;
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean e4mcStarted = new AtomicBoolean();
    private final AtomicBoolean streamStarted = new AtomicBoolean();
    private final CommunityClientConnection webrtc;
    private final ScheduledExecutorService scheduler = Executors.newSingleThreadScheduledExecutor(runnable -> {
        Thread thread = new Thread(runnable, "aether-join-fallback");
        thread.setDaemon(true);
        return thread;
    });
    private volatile E4mcJoinConnection e4mc;
    private volatile RelayStreamConnection stream;

    FallbackJoinConnection(NostrProtocol.Identity identity, NostrRelay relay,
                           CommunityServer server, Consumer<Throwable> errorListener) throws IOException {
        this.identity = identity;
        this.relay = relay;
        this.server = server;
        this.errorListener = errorListener;
        // The WebRTC leg's own error reporting is swallowed on purpose: its
        // failure is not final yet, the e4mc relay leg may still connect.
        webrtc = new CommunityClientConnection(identity, relay, server, null);
        webrtc.ready().whenComplete((port, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                verifyGameFlow(port);
            } else if (!ready.isDone()) {
                startE4mcFallback();
            }
        });
        scheduler.schedule(() -> {
            if (!closed.get() && !ready.isDone()) {
                startE4mcFallback();
            }
        }, DIRECT_GRACE_MS, TimeUnit.MILLISECONDS);
    }

    /**
     * The direct leg reports ready when its local port accepts — long before
     * the login completes. If no game bytes flow, the leg's path died
     * mid-login: start the e4mc leg right away and let the legs race. A leg
     * that starts flowing within one more window can still win.
     */
    private void verifyGameFlow(int port) {
        scheduler.schedule(() -> {
            if (closed.get() || ready.isDone()) {
                return;
            }
            if (gameFlowing()) {
                LOGGER.info("Direct WebRTC game data is flowing");
                if (ready.complete(port)) {
                    scheduler.shutdownNow();
                    closeStreamQuietly();
                    closeE4mcQuietly();
                } else {
                    // A fallback leg is carrying the game, but this leg
                    // connected too. Keep it open: its voice channel is the
                    // only path voice can take (fallback latency is seconds).
                    LOGGER.info("Direct WebRTC connected after a fallback leg; keeping it for voice");
                }
            } else {
                LOGGER.warn("Direct WebRTC leg connected but no game data is flowing; starting the e4mc relay leg now");
                startE4mcFallback();
                scheduler.schedule(() -> {
                    if (!closed.get() && !ready.isDone() && gameFlowing()
                            && ready.complete(port)) {
                        scheduler.shutdownNow();
                        closeStreamQuietly();
                        closeE4mcQuietly();
                    }
                }, 15_000, TimeUnit.MILLISECONDS);
            }
        }, DIRECT_FLOW_CHECK_MS, TimeUnit.MILLISECONDS);
    }

    private boolean gameFlowing() {
        long last = webrtc.gameLastActivityMillis();
        return last > 0 && System.currentTimeMillis() - last <= 5_000;
    }

    private void startE4mcFallback() {
        if (closed.get() || !e4mcStarted.compareAndSet(false, true)) {
            return;
        }
        if (!e4mcEnabled()) {
            // Operator opt-out (mirrors the host's AETHER_E4MC=off): skip the
            // relay leg entirely and go straight to the relay stream.
            startStreamFallback();
            return;
        }
        LOGGER.info("Direct WebRTC path not connected; starting the e4mc relay leg");
        E4mcJoinConnection created = new E4mcJoinConnection(identity, relay, server, null);
        e4mc = created;
        created.ready().whenComplete((port, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                if (ready.complete(port)) {
                    scheduler.shutdownNow();
                    // Do not close the WebRTC leg: it may still connect in the
                    // background and then carry voice at lower latency. Until
                    // (unless) it does, voice rides the same e4mc tunnel.
                    LOGGER.info("E4mc relay connected; WebRTC leg keeps trying in the background for voice");
                    String domain = created.domain();
                    if (domain != null) {
                        webrtc.useE4mcVoice(domain);
                    }
                } else {
                    created.close();
                }
            } else if (!ready.isDone()) {
                String reason = created.closeReason();
                if (reason != null && (reason.contains("offline or not listed")
                        || reason.contains("too many requests"))) {
                    // The host refused this join outright; the stream leg
                    // would get the same refusal. Fail now with the host's
                    // reason instead of burning another round-trip.
                    IOException failure = new IOException(reason);
                    ready.completeExceptionally(failure);
                    if (errorListener != null) {
                        errorListener.accept(failure);
                    }
                } else {
                    startStreamFallback();
                }
            }
        });
        // A host panel without e4mc support (or with it turned off) simply
        // never answers with a domain. Fall through to the relay stream
        // instead of hanging until the outer timeout.
        scheduler.schedule(() -> {
            if (closed.get() || ready.isDone() || e4mc != created || created.ready().isDone()) {
                return;
            }
            LOGGER.warn("E4mc relay leg unanswered; falling back to the relay stream");
            created.close();
        }, E4MC_ANSWER_TIMEOUT_MS, TimeUnit.MILLISECONDS);
    }

    private void startStreamFallback() {
        if (closed.get() || !streamStarted.compareAndSet(false, true)) {
            return;
        }
        LOGGER.info("Starting the relay stream leg");
        RelayStreamConnection created = new RelayStreamConnection(identity, relay, server, error -> {
            if (closed.get() || ready.isDone()) {
                return;
            }
            ready.completeExceptionally(error);
            if (errorListener != null) {
                errorListener.accept(error);
            }
        });
        stream = created;
        created.ready().whenComplete((port, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                if (ready.complete(port)) {
                    scheduler.shutdownNow();
                    // Do not close the WebRTC leg: it may still connect in the
                    // background and then carry voice, which the stream cannot.
                    LOGGER.info("Relay stream connected; WebRTC leg keeps trying in the background for voice");
                } else {
                    created.close();
                }
            }
        });
        // A host panel without stream support simply never answers stream_open.
        // Fail with an actionable message instead of hanging until the outer timeout.
        scheduler.schedule(() -> {
            if (closed.get() || ready.isDone() || stream != created || created.ready().isDone()) {
                return;
            }
            IOException error = new IOException("the host did not answer via relay — make sure the host panel "
                    + "and this mod are both up to date (same release)");
            ready.completeExceptionally(error);
            if (errorListener != null) {
                errorListener.accept(error);
            }
        }, STREAM_ANSWER_TIMEOUT_MS, TimeUnit.MILLISECONDS);
    }

    /** The e4mc relay leg can be turned off with {@code -Daether.e4mc=off}
     *  (the CI bridge test does this to exercise the relay-stream leg). */
    static boolean e4mcEnabled() {
        String value = System.getProperty("aether.e4mc", "true").trim();
        return !value.equalsIgnoreCase("off") && !value.equalsIgnoreCase("false") && !value.equals("0");
    }

    private void closeStreamQuietly() {
        RelayStreamConnection current = stream;
        if (current != null) {
            current.close();
        }
    }

    private void closeE4mcQuietly() {
        E4mcJoinConnection current = e4mc;
        if (current != null) {
            current.close();
        }
    }

    @Override
    public CompletableFuture<Integer> ready() {
        return ready;
    }

    @Override
    public void handleSignal(NostrProtocol.Message message) {
        if (closed.get() || message == null) {
            return;
        }
        webrtc.handleSignal(message);
        E4mcJoinConnection currentE4mc = e4mc;
        if (currentE4mc != null) {
            currentE4mc.handleSignal(message);
        }
        RelayStreamConnection currentStream = stream;
        if (currentStream != null) {
            currentStream.handleSignal(message);
        }
    }

    @Override
    public boolean isClosed() {
        return closed.get() || ready.isCompletedExceptionally();
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        scheduler.shutdownNow();
        webrtc.close();
        closeE4mcQuietly();
        closeStreamQuietly();
        ready.completeExceptionally(new IOException("Community connection closed"));
    }
}
