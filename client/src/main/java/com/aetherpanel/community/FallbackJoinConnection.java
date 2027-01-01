package com.aetherpanel.community;

import java.io.IOException;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * One join attempt with four transports raced in parallel; the first to
 * connect carries the game:
 * <ol>
 *   <li>direct WebRTC (with TURN when configured), started immediately;</li>
 *   <li>the router-mapped direct TCP endpoint, when the host panel managed
 *       to open a port forward on its router automatically (PCP/NAT-PMP/
 *       UPnP) and offers the public address over the encrypted channel —
 *       a plain TCP dial, like a classic port-forwarded server;</li>
 *   <li>the e4mc relay: the host panel tunnels the server through the public
 *       e4mc relay network and hands this player the assigned domain,
 *       started after a short delay if WebRTC has not won yet;</li>
 *   <li>the relay-carried byte stream over the Nostr relays, started a few
 *       seconds in if still nothing has connected.</li>
 * </ol>
 * The legs used to run strictly in sequence (10s + 20s + 15s), which made
 * every hard-NAT join look like a timeout or disconnect. Racing them keeps
 * the worst case at a few seconds of "joining" instead. When a fallback leg
 * wins, the WebRTC leg is kept alive in the background: when it connects,
 * its voice channel opens and voice works even though the game rides the
 * fallback. Signals are forwarded to every leg; each leg only accepts its
 * own session.
 */
final class FallbackJoinConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(FallbackJoinConnection.class);
    /** Delay before the e4mc relay leg also starts (in parallel with the
     *  direct leg). Direct ICE on an easy NAT connects well inside this; a
     *  doomed direct attempt must not stall the join for half a minute, so
     *  the well-trodden e4mc tunnel starts racing almost immediately. */
    private static final long E4MC_START_DELAY_MS = 1_500;
    /** Delay before the relay-stream leg also starts (in parallel). */
    private static final long STREAM_START_DELAY_MS = 7_000;
    /** How long the e4mc leg may stay unanswered before the stream leg starts. */
    private static final long E4MC_ANSWER_TIMEOUT_MS = 20_000;
    /** How long the relay stream may stay unanswered before the join fails clearly. */
    private static final long STREAM_ANSWER_TIMEOUT_MS = 15_000;
    /** Silence on a just-won direct leg that means it died mid-login. Only
     *  applies while login is still early (few bytes moved); after that the
     *  leg is proven and unmonitored. Keeps a dead leg from hanging the
     *  game client until its own timeout: the join restarts on fallbacks. */
    private static final long DIRECT_SILENCE_MS = 9_000;
    private static final long DIRECT_PROVEN_BYTES = 64 * 1024;

    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final CommunityServer server;
    private final Consumer<Throwable> errorListener;
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean e4mcStarted = new AtomicBoolean();
    private final AtomicBoolean streamStarted = new AtomicBoolean();
    private final AtomicBoolean tornDown = new AtomicBoolean();
    private volatile long directWonAtMs;
    private final CommunityClientConnection webrtc;
    private final ScheduledExecutorService scheduler = Executors.newSingleThreadScheduledExecutor(runnable -> {
        Thread thread = new Thread(runnable, "aether-join-fallback");
        thread.setDaemon(true);
        return thread;
    });
    private volatile E4mcJoinConnection e4mc;
    private volatile RelayStreamConnection stream;
    private final String tcpSession = NostrProtocol.newSession();
    /** All direct-TCP attempts (router-mapped IPv4 and public IPv6 are both
     *  offered as separate endpoints); the first to connect wins. */
    private final List<DirectTcpJoinConnection> tcpLegs = new CopyOnWriteArrayList<>();
    /** Cloudflare quick-tunnel attempts offered by the host panel; the
     *  first to connect wins, like any other fallback leg. */
    private final List<CloudflareJoinConnection> cfLegs = new CopyOnWriteArrayList<>();

    FallbackJoinConnection(NostrProtocol.Identity identity, NostrRelay relay,
                           CommunityServer server, Consumer<Throwable> errorListener) throws IOException {
        this.identity = identity;
        this.relay = relay;
        this.server = server;
        this.errorListener = errorListener;
        // Pre-win failures of the WebRTC leg are handled by the whenComplete
        // below (they start the e4mc leg). Post-win failures — the leg dies
        // after ready already completed, so whenComplete never fires again —
        // arrive here: tear the join down and let the outer retry rerun it.
        webrtc = new CommunityClientConnection(identity, relay, server, error -> {
            if (closed.get() || tornDown.get()) {
                return;
            }
            if (ready.isDone() && !ready.isCompletedExceptionally()) {
                failAfterWin(error instanceof IOException ? (IOException) error
                        : new IOException(String.valueOf(error)));
            }
        });
        webrtc.ready().whenComplete((port, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                LOGGER.info("Direct WebRTC leg connected");
                if (ready.complete(port)) {
                    // Win immediately, with no proving window: game bytes can
                    // only flow after the client attaches, which happens right
                    // after this completion — holding the win to "observe
                    // flow" first would guarantee the direct leg never wins
                    // and every session rides a relay. A leg that dies
                    // mid-login is caught by the silence monitor instead.
                    directWonAtMs = System.currentTimeMillis();
                    closeStreamQuietly();
                    closeE4mcQuietly();
                    closeTcpQuietly();
                    closeCfQuietly();
                    monitorDirectSilence();
                } else {
                    // A fallback leg is carrying the game, but this leg
                    // connected too. Keep it open: its voice channel is the
                    // only path voice can take (fallback latency is seconds).
                    LOGGER.info("Direct WebRTC connected after a fallback leg; keeping it for voice");
                }
            } else if (!ready.isDone()) {
                startE4mcFallback();
            }
        });
        // Ask the host for its router-mapped direct TCP endpoint (if any).
        // Hosts without a mapping simply never reply; the other legs race on.
        sendTcpOpenRequest();
        scheduler.schedule(() -> {
            if (!closed.get() && !ready.isDone()) {
                startE4mcFallback();
            }
        }, E4MC_START_DELAY_MS, TimeUnit.MILLISECONDS);
        scheduler.schedule(() -> {
            if (!closed.get() && !ready.isDone()) {
                startStreamFallback();
            }
        }, STREAM_START_DELAY_MS, TimeUnit.MILLISECONDS);
    }

    private void sendTcpOpenRequest() {
        try {
            NostrProtocol.Message request = NostrProtocol.Message.control("tcp_open",
                    identity.publicKey(), server.hostKey(), tcpSession).withServer(server.id());
            NostrProtocol.Event event = NostrProtocol.signDirect(identity,
                    NostrProtocol.selfTopic(server.hostKey()), server.hostKey(), request.toJsonString());
            relay.publish(event);
        } catch (RuntimeException e) {
            LOGGER.debug("Direct TCP endpoint request failed: {}", e.getMessage());
        }
    }

    private void startTcpLeg(NostrProtocol.Message message) {
        if (closed.get() || ready.isDone() || tcpLegs.size() >= 4) {
            return;
        }
        String host = message.name();
        Integer port = message.port();
        if (host == null || host.isBlank() || port == null || port < 1 || port > 65535) {
            LOGGER.warn("Ignoring malformed tcp_endpoint (host/port missing)");
            return;
        }
        LOGGER.info("Host offered a direct TCP endpoint ({}:{}); trying it in parallel", host, port);
        DirectTcpJoinConnection created = new DirectTcpJoinConnection(host, port);
        tcpLegs.add(created);
        created.ready().whenComplete((tcpPort, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                if (ready.complete(tcpPort)) {
                    LOGGER.info("Direct TCP leg connected; game now rides a plain TCP connection");
                    closeStreamQuietly();
                    closeTcpLegsExcept(created);
                    closeCfQuietly();
                    // The e4mc leg, if it connects later, is reaped by its own
                    // completion (voice grab + close); the WebRTC leg stays
                    // for voice. Nothing else to tear down here.
                } else {
                    created.close();
                }
            }
            // Failure is not fatal: the other legs are still racing.
        });
    }

    private void startCfLeg(NostrProtocol.Message message) {
        if (closed.get() || ready.isDone() || cfLegs.size() >= 2) {
            return;
        }
        String url = message.serverUrl();
        if (url == null || url.isBlank()) {
            LOGGER.warn("Ignoring malformed cf_endpoint (no tunnel URL)");
            return;
        }
        LOGGER.info("Host offered a Cloudflare tunnel endpoint; trying it in parallel");
        CloudflareJoinConnection created = new CloudflareJoinConnection(url);
        cfLegs.add(created);
        created.ready().whenComplete((cfPort, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                if (ready.complete(cfPort)) {
                    LOGGER.info("Cloudflare leg connected; game now rides the Cloudflare tunnel");
                    closeStreamQuietly();
                    closeTcpQuietly();
                    closeCfLegsExcept(created);
                } else {
                    created.close();
                }
            }
            // Failure is not fatal: the other legs are still racing.
        });
    }

    /**
     * Watches a just-won direct leg during early login. The game client
     * attaches right after ready completes, so bytes must arrive quickly;
     * sustained silence while login is still early means the leg died
     * mid-login (the classic ICE-died-after-auth hang). A leg that has
     * already moved a meaningful amount of data is proven and unmonitored.
     */
    private void monitorDirectSilence() {
        try {
            scheduler.schedule(() -> {
                if (closed.get() || tornDown.get()) {
                    return;
                }
                if (webrtc.gameTotalBytes() >= DIRECT_PROVEN_BYTES) {
                    return;
                }
                long now = System.currentTimeMillis();
                long last = webrtc.gameLastActivityMillis();
                boolean silent = last == 0
                        ? now - directWonAtMs > DIRECT_SILENCE_MS
                        : now - last > DIRECT_SILENCE_MS;
                if (silent) {
                    failAfterWin(new IOException("direct leg went silent during login"));
                    return;
                }
                monitorDirectSilence();
            }, 3_000, TimeUnit.MILLISECONDS);
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // Scheduler shut down: the join was decided or closed elsewhere.
        }
    }

    /**
     * Tears the whole join down after the direct leg already won it (the leg
     * died mid-login or mid-session, so the ready future can no longer
     * report the failure). Closing the join closes the loopback socket,
     * which disconnects the game client immediately instead of leaving it
     * hanging, and the error listener lets the outer side retry the join
     * on the fallback legs.
     */
    private void failAfterWin(IOException failure) {
        if (!tornDown.compareAndSet(false, true)) {
            return;
        }
        LOGGER.warn("Direct leg failed after winning the join ({}); restarting the join via fallbacks",
                failure.getMessage());
        close();
        if (errorListener != null) {
            errorListener.accept(failure);
        }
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
        LOGGER.info("Starting the e4mc relay leg in parallel");
        E4mcJoinConnection created = new E4mcJoinConnection(identity, relay, server, null);
        e4mc = created;
        created.ready().whenComplete((port, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                if (ready.complete(port)) {
                    closeStreamQuietly();
                    closeTcpQuietly();
                    closeCfQuietly();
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
                    // The game already rides another leg (direct TCP or
                    // WebRTC). The e4mc tunnel can still carry voice, so
                    // hand its domain to the voice upgrade before closing
                    // the now-redundant game leg.
                    String domain = created.domain();
                    if (domain != null) {
                        webrtc.useE4mcVoice(domain);
                    }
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
            // In a parallel race a dead stream leg must not kill the join
            // while the e4mc leg is still trying.
            E4mcJoinConnection e4mcNow = e4mc;
            if (e4mcNow != null && !e4mcNow.ready().isDone()) {
                LOGGER.info("Relay stream leg failed ({}); the e4mc leg is still trying",
                        error.getMessage());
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
                    closeTcpQuietly();
                    closeCfQuietly();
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

    private void closeTcpQuietly() {
        for (DirectTcpJoinConnection leg : tcpLegs) {
            leg.close();
        }
        tcpLegs.clear();
    }

    private void closeCfQuietly() {
        for (CloudflareJoinConnection leg : cfLegs) {
            leg.close();
        }
        cfLegs.clear();
    }

    private void closeCfLegsExcept(CloudflareJoinConnection winner) {
        for (CloudflareJoinConnection leg : cfLegs) {
            if (leg != winner) {
                leg.close();
            }
        }
    }

    private void closeTcpLegsExcept(DirectTcpJoinConnection winner) {
        for (DirectTcpJoinConnection leg : tcpLegs) {
            if (leg != winner) {
                leg.close();
            }
        }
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
        if ("tcp_endpoint".equals(message.type()) && tcpSession.equals(message.session())) {
            startTcpLeg(message);
            return;
        }
        if ("cf_endpoint".equals(message.type()) && tcpSession.equals(message.session())) {
            startCfLeg(message);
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
        closeTcpQuietly();
        closeCfQuietly();
        ready.completeExceptionally(new IOException("Community connection closed"));
    }
}
