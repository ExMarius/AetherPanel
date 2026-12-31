package com.aetherpanel.community;

import java.io.IOException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * One join attempt with two transports: direct WebRTC first, and the
 * relay-carried stream as an automatic fallback when no direct path exists
 * between the two networks. Signals are forwarded to both legs; each leg
 * only accepts messages for its own session, so the legs never interfere.
 */
final class FallbackJoinConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(FallbackJoinConnection.class);
    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final CommunityServer server;
    private final Consumer<Throwable> errorListener;
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final AtomicBoolean closed = new AtomicBoolean();
    private final CommunityClientConnection webrtc;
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
                ready.complete(port);
            } else if (!ready.isDone()) {
                startStreamFallback();
            }
        });
    }

    private void startStreamFallback() {
        if (closed.get() || stream != null) {
            return;
        }
        LOGGER.info("Direct WebRTC path failed; falling back to the relay stream");
        RelayStreamConnection created = new RelayStreamConnection(identity, relay, server, error -> {
            if (closed.get()) {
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
                ready.complete(port);
            }
        });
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
        webrtc.close();
        RelayStreamConnection current = stream;
        if (current != null) {
            current.close();
        }
        ready.completeExceptionally(new IOException("Community connection closed"));
    }
}
