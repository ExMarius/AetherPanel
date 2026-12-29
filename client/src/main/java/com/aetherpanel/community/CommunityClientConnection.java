package com.aetherpanel.community;

import java.io.IOException;
import java.net.Socket;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** One outgoing community connection and its loopback Minecraft endpoint. */
final class CommunityClientConnection implements AutoCloseable {
    private static final Logger LOGGER = LoggerFactory.getLogger(CommunityClientConnection.class);
    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final CommunityServer server;
    private final String session = NostrProtocol.newSession();
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final Consumer<Throwable> errorListener;
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean failed = new AtomicBoolean();
    private volatile WebRtcPeer peer;
    private volatile LoopbackProxy proxy;
    private volatile String closeReason = "unspecified";

    CommunityClientConnection(NostrProtocol.Identity identity, NostrRelay relay,
                              CommunityServer server, Consumer<Throwable> errorListener) throws IOException {
        this.identity = identity;
        this.relay = relay;
        this.server = server;
        this.errorListener = errorListener;
        WebRtcPeer created = new WebRtcPeer(identity.publicKey(), server.hostKey(), session, true,
                new WebRtcPeer.Listener() {
            @Override
            public void onSignal(NostrProtocol.Message message) {
                send(message);
            }

            @Override
            public void onOpen(DataChannelBridge bridge) {
                openLoopback(bridge);
            }

            @Override
            public void onError(Throwable error) {
                fail(error);
            }
        });
        peer = created;
        created.startOffer();
    }

    CompletableFuture<Integer> ready() {
        return ready;
    }

    String session() {
        return session;
    }

    String hostKey() {
        return server.hostKey();
    }

    boolean isClosed() {
        return closed.get();
    }

    void handleSignal(NostrProtocol.Message message) {
        if (closed.get() || message == null || !server.hostKey().equals(message.from())
                || !identity.publicKey().equals(message.to())
                || !session.equals(message.session())) {
            return;
        }
        WebRtcPeer current = peer;
        if (current == null) {
            return;
        }
        switch (message.type()) {
            case "answer" -> current.setRemoteDescription("answer", message.sdp());
            case "candidate" -> current.addCandidate(message);
            case "bye" -> {
                closeReason = "host sent bye";
                close();
            }
            default -> {
                // Ignore unrelated messages.
            }
        }
    }

    private void openLoopback(DataChannelBridge bridge) {
        if (closed.get()) {
            bridge.close();
            return;
        }
        try {
            LoopbackProxy created = new LoopbackProxy(socket -> attach(bridge, socket));
            proxy = created;
            if (!ready.complete(created.port())) {
                created.close();
            }
        } catch (IOException | RuntimeException e) {
            fail(e);
        }
    }

    private void attach(DataChannelBridge bridge, Socket socket) {
        try {
            bridge.attach(socket);
        } catch (IOException | RuntimeException e) {
            try {
                socket.close();
            } catch (IOException ignored) {
            }
            fail(e);
        }
    }

    private void send(NostrProtocol.Message message) {
        if (closed.get()) {
            return;
        }
        NostrProtocol.Event event = NostrProtocol.signDirect(identity,
                NostrProtocol.selfTopic(server.hostKey()), server.hostKey(), message.toJsonString());
        relay.publish(event);
    }

    private void fail(Throwable error) {
        if (!failed.compareAndSet(false, true)) {
            return;
        }
        closeReason = error == null ? "unknown error" : error.toString();
        LOGGER.warn("Community connection failed for session " + session, error);
        ready.completeExceptionally(error);
        if (errorListener != null) {
            errorListener.accept(error);
        }
        close();
    }

    @Override
    public void close() {
        if (closed.get()) {
            return;
        }
        if (!failed.get()) {
            try {
                send(NostrProtocol.Message.control("bye", identity.publicKey(),
                        server.hostKey(), session));
            } catch (RuntimeException ignored) {
            }
        }
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        if ("unspecified".equals(closeReason)) {
            closeReason = "local close";
        }
        LOGGER.info("Closing community connection for session {}; reason={}", session, closeReason);
        LoopbackProxy currentProxy = proxy;
        if (currentProxy != null) {
            currentProxy.close();
        }
        WebRtcPeer currentPeer = peer;
        if (currentPeer != null) {
            currentPeer.close();
        }
        ready.completeExceptionally(new IOException("Community connection closed (" + closeReason + ")"));
    }
}
