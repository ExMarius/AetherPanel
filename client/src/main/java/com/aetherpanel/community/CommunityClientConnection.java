package com.aetherpanel.community;

import java.io.IOException;
import java.net.Socket;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** One outgoing community connection and its loopback Minecraft endpoint. */
final class CommunityClientConnection implements JoinConnection {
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
    private volatile UdpVoiceForwarder voiceForwarder;
    private volatile String closeReason = "unspecified";
    private volatile boolean offerStarted;
    private volatile boolean offerSent;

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
            public void onVoiceChannel(DatagramChannel channel) {
                openVoice(channel);
            }

            @Override
            public void onError(Throwable error) {
                fail(error);
            }
        });
        peer = created;
        // Bind the voice forwarder now, before login: the voice mod's first
        // auth packets must not land on a closed port while the voice channel
        // is still opening. The channel adapter buffers packets until open.
        DatagramChannel voice = created.voiceChannel();
        if (voice != null) {
            openVoice(voice);
        }
        // Send the offer only after a relay confirmed the subscription to our own topic,
        // so the answer or a refusal cannot be sent while nobody is listening.
        relay.selfSubscribed().whenComplete((ignored, error) -> {
            offerStarted = true;
            try {
                created.startOffer();
            } catch (RuntimeException e) {
                fail(e);
            }
        });
    }

    /** Test diagnostics: where the offer stopped when no answer or refusal arrived. */
    String diagnostics() {
        return "selfSubscribed=" + relay.selfSubscribed().isDone() + " offerStarted=" + offerStarted
                + " offerSent=" + offerSent + " closed=" + closed.get() + " closeReason=" + closeReason
                + " readyDone=" + ready.isDone() + " relays=" + relay.diagnostics();
    }

    @Override
    public CompletableFuture<Integer> ready() {
        return ready;
    }

    String session() {
        return session;
    }

    String hostKey() {
        return server.hostKey();
    }

    @Override
    public boolean isClosed() {
        return closed.get();
    }

    @Override
    public void handleSignal(NostrProtocol.Message message) {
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
                closeReason = describeHostReason(message.reason());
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

    /**
     * Starts local UDP voice forwarding for this connection. The game client's
     * voice mod targets 127.0.0.1 (our loopback address) with the usual voice
     * port; the forwarder carries those datagrams to the host's voice server.
     * Best-effort: if the port is taken, the game connection is unaffected.
     */
    private void openVoice(DatagramChannel channel) {
        // Already forwarding (started at construction): keep the channel open.
        if (voiceForwarder != null) {
            return;
        }
        if (closed.get()) {
            channel.close();
            return;
        }
        int port = voicePort();
        try {
            UdpVoiceForwarder created = new UdpVoiceForwarder(channel, port);
            voiceForwarder = created;
            LOGGER.info("Voice forwarding on 127.0.0.1:" + port + " for session " + session);
        } catch (IOException | RuntimeException e) {
            LOGGER.warn("Voice forwarding unavailable on port " + port + ": " + e.getMessage());
            channel.close();
        }
    }

    private static int voicePort() {
        try {
            int port = Integer.parseInt(System.getProperty("aether.voice.port", "24454").trim());
            if (port >= 1 && port <= 65535) {
                return port;
            }
        } catch (RuntimeException ignored) {
        }
        return 24454;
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
        // The offer names the public server, so the host can refuse servers that are not listed.
        NostrProtocol.Message outgoing = "offer".equals(message.type()) ? message.withServer(server.id()) : message;
        if ("offer".equals(message.type())) {
            offerSent = true;
        }
        NostrProtocol.Event event = NostrProtocol.signDirect(identity,
                NostrProtocol.selfTopic(server.hostKey()), server.hostKey(), outgoing.toJsonString());
        relay.publish(event);
    }

    /** Turns the host's short reason code into a message a player can act on. */
    static String describeHostReason(String reason) {
        if (reason == null) {
            return "host closed the connection";
        }
        return switch (reason) {
            case "not_listed" -> "the server is offline or not listed";
            case "busy" -> "the host is busy, try again later";
            case "direct_connection_failed" -> "no direct path between the networks (the relay could not be reached either)";
            case "setup_timeout" -> "the host did not answer in time (host overloaded or an older panel build?)";
            case "host_error" -> "the host could not start the connection (is the host panel up to date?)";
            case "server_unreachable" -> "the host could not reach its Minecraft server";
            case "stream_closed" -> "the host closed the connection";
            case "rate_limited" -> "too many requests, try again in a minute";
            case "e4mc_unavailable" -> "the host has the e4mc relay turned off or could not reach it";
            default -> "host closed the connection";
        };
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
        UdpVoiceForwarder currentVoice = voiceForwarder;
        if (currentVoice != null) {
            currentVoice.close();
        }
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
