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
 * One join attempt with two transports: direct WebRTC first, and the
 * relay-carried stream as an automatic fallback when no direct path exists
 * between the two networks. The stream starts as soon as the WebRTC leg
 * fails, or after a short grace period if it still has not connected — a
 * direct attempt that will never arrive must not stall the join for half a
 * minute. Whichever leg connects first carries the game. If the relay stream
 * wins, the WebRTC leg is kept alive in the background: when it connects, its
 * voice channel opens and voice works even though the game rides the stream.
 * Signals are forwarded to both legs; each leg only accepts its own session.
 */
final class FallbackJoinConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(FallbackJoinConnection.class);
    /** Grace period for the direct leg before the relay stream also starts.
     *  Short on purpose: the player should be in the game within seconds, and
     *  a doomed direct attempt must not stall the join. Starting later would
     *  save the host one rate-limit token when direct works, nothing more. */
    private static final long STREAM_DELAY_MS = 1000;
    /** How long the relay stream may stay unanswered before the join fails clearly. */
    private static final long STREAM_ANSWER_TIMEOUT_MS = 20_000;

    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final CommunityServer server;
    private final Consumer<Throwable> errorListener;
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean streamStarted = new AtomicBoolean();
    private final CommunityClientConnection webrtc;
    private final ScheduledExecutorService scheduler = Executors.newSingleThreadScheduledExecutor(runnable -> {
        Thread thread = new Thread(runnable, "aether-join-fallback");
        thread.setDaemon(true);
        return thread;
    });
    private volatile RelayStreamConnection stream;

    FallbackJoinConnection(NostrProtocol.Identity identity, NostrRelay relay,
                           CommunityServer server, Consumer<Throwable> errorListener) throws IOException {
        this.identity = identity;
        this.relay = relay;
        this.server = server;
        this.errorListener = errorListener;
        // The WebRTC leg's own error reporting is swallowed on purpose: its
        // failure is not final yet, the relay-stream fallback may still connect.
        webrtc = new CommunityClientConnection(identity, relay, server, null);
        webrtc.ready().whenComplete((port, error) -> {
            if (closed.get()) {
                return;
            }
            if (error == null) {
                if (ready.complete(port)) {
                    scheduler.shutdownNow();
                    closeStreamQuietly();
                } else {
                    // The relay stream is carrying the game, but this leg
                    // connected too. Keep it open: its voice channel is the
                    // only path voice can take (relay latency is seconds).
                    LOGGER.info("Direct WebRTC connected after the relay stream; keeping it for voice");
                }
            } else if (!ready.isDone()) {
                startStreamFallback();
            }
        });
        scheduler.schedule(() -> {
            if (!closed.get() && !ready.isDone()) {
                startStreamFallback();
            }
        }, STREAM_DELAY_MS, TimeUnit.MILLISECONDS);
    }

    private void startStreamFallback() {
        if (closed.get() || !streamStarted.compareAndSet(false, true)) {
            return;
        }
        LOGGER.info("Direct WebRTC path not connected; starting the relay stream");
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

    private void closeStreamQuietly() {
        RelayStreamConnection current = stream;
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
        RelayStreamConnection current = stream;
        if (current != null) {
            current.handleSignal(message);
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
        closeStreamQuietly();
        ready.completeExceptionally(new IOException("Community connection closed"));
    }
}
