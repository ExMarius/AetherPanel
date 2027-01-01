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
    private volatile DatagramChannel webrtcVoice;
    private volatile DatagramTransport activeVoiceTransport;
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

    /** Total game payload bytes on the direct leg, both directions. */
    long gameTotalBytes() {
        WebRtcPeer current = peer;
        return current == null ? 0 : current.totalGameBytes();
    }

    /** Last game-data activity on the direct leg (0 = nothing flowed yet). */
    long gameLastActivityMillis() {
        WebRtcPeer current = peer;
        return current == null ? 0 : current.lastGameActivityMillis();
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
            case "candidates" -> {
                if (message.candidates() != null) {
                    for (NostrProtocol.Message.IceCandidate entry : message.candidates()) {
                        current.addCandidate(iceMessage(message, entry));
                    }
                }
            }
            case "bye" -> {
                closeReason = describeHostReason(message.reason());
                close();
            }
            default -> {
                // Ignore unrelated messages.
            }
        }
    }

    private static NostrProtocol.Message iceMessage(NostrProtocol.Message batch,
                                                    NostrProtocol.Message.IceCandidate entry) {
        return NostrProtocol.Message.ice("candidate", batch.from(), batch.to(), batch.session(),
                entry.candidate(), entry.sdpMid(),
                entry.sdpMLineIndex() == null ? 0 : entry.sdpMLineIndex(), entry.serverUrl());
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
        webrtcVoice = channel;
        // If the game is riding the e4mc relay, voice starts there; when the
        // WebRTC voice channel actually opens, upgrade back to it (lower
        // latency). The previous transport is closed only on this upgrade:
        // switching TO e4mc keeps the WebRTC channel alive for exactly this.
        channel.open().whenComplete((ignored, error) -> {
            if (error != null || closed.get()) {
                return;
            }
            UdpVoiceForwarder forwarder = voiceForwarder;
            if (forwarder != null && activeVoiceTransport instanceof E4mcVoiceChannel) {
                forwarder.setChannel(channel, true);
                activeVoiceTransport = channel;
                LOGGER.info("Voice upgraded from the e4mc relay to direct WebRTC");
            }
        });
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
            UdpVoiceForwarder created = acquireVoiceForwarder(channel, port, false);
            voiceForwarder = created;
            activeVoiceTransport = channel;
            LOGGER.info("Voice forwarding on 127.0.0.1:" + port + " for session " + session);
        } catch (IOException | RuntimeException e) {
            LOGGER.warn("Voice forwarding unavailable on port " + port + ": " + e.getMessage());
            channel.close();
        }
    }

    /**
     * Carries voice through the e4mc relay tunnel instead of WebRTC. Used
     * when the game itself rides e4mc (or the direct leg never opened its
     * voice channel): without this, voice would silently never work on that
     * path. No-op when WebRTC voice is already open. Best-effort: a failed
     * relay voice connection leaves the game connection unaffected.
     */
    void useE4mcVoice(String domain) {
        if (closed.get() || domain == null || domain.isBlank()) {
            return;
        }
        DatagramChannel webrtc = webrtcVoice;
        if (webrtc != null && webrtc.open().isDone() && !webrtc.open().isCompletedExceptionally()) {
            return;
        }
        if (activeVoiceTransport instanceof E4mcVoiceChannel) {
            return;
        }
        E4mcVoiceChannel transport;
        try {
            transport = new E4mcVoiceChannel(domain);
        } catch (IOException | RuntimeException e) {
            LOGGER.warn("E4mc relay voice unavailable: {}", e.getMessage());
            return;
        }
        UdpVoiceForwarder forwarder = voiceForwarder;
        if (forwarder != null) {
            // Keep the WebRTC channel open (do not close it): it may still
            // open in the background and then takes voice back over.
            forwarder.setChannel(transport, false);
            activeVoiceTransport = transport;
            LOGGER.info("Voice now rides the e4mc relay");
            return;
        }
        if (closed.get()) {
            transport.close();
            return;
        }
        int port = voicePort();
        try {
            UdpVoiceForwarder created = acquireVoiceForwarder(transport, port, false);
            voiceForwarder = created;
            activeVoiceTransport = transport;
            LOGGER.info("Voice forwarding on 127.0.0.1:" + port + " via the e4mc relay");
        } catch (IOException | RuntimeException e) {
            LOGGER.warn("Voice forwarding unavailable on port " + port + ": " + e.getMessage());
            transport.close();
        }
    }

    // One UDP voice forwarder per process, shared by every connection leg
    // and handed over via setChannel. Fallback legs churn connections faster
    // than the previous leg released 127.0.0.1:24454, so per-connection
    // forwards kept failing their bind ("Address already in use") and voice
    // died on every retry cycle. Refcounted: the socket closes only when
    // the last user releases it.
    private static final Object SHARED_VOICE_LOCK = new Object();
    private static UdpVoiceForwarder sharedVoiceForwarder;
    private static int sharedVoicePort = -1;
    private static int sharedVoiceUsers;

    private static UdpVoiceForwarder acquireVoiceForwarder(DatagramTransport channel, int port,
                                                           boolean closePrevious) throws IOException {
        synchronized (SHARED_VOICE_LOCK) {
            UdpVoiceForwarder shared = sharedVoiceForwarder;
            if (shared != null && !shared.isClosed() && sharedVoicePort == port) {
                shared.setChannel(channel, closePrevious);
                sharedVoiceUsers++;
                return shared;
            }
            UdpVoiceForwarder created = new UdpVoiceForwarder(channel, port);
            sharedVoiceForwarder = created;
            sharedVoicePort = port;
            sharedVoiceUsers = 1;
            return created;
        }
    }

    private static void releaseVoiceForwarder(UdpVoiceForwarder forwarder,
                                              DatagramTransport releasedTransport) {
        if (forwarder == null) {
            return;
        }
        synchronized (SHARED_VOICE_LOCK) {
            if (forwarder != sharedVoiceForwarder) {
                forwarder.close();
                return;
            }
            if (--sharedVoiceUsers > 0) {
                // Another leg still uses it; park it on the sink so packets
                // stop flowing into this closed connection's transport. (If
                // this leg was already superseded, leave the channel alone.)
                if (forwarder.currentChannel() == releasedTransport) {
                    forwarder.setChannel(NOOP_VOICE_TRANSPORT, false);
                }
                return;
            }
            sharedVoiceForwarder = null;
            sharedVoicePort = -1;
            forwarder.close();
        }
    }

    /** Sink that parks the shared voice forwarder between connections. */
    private static final DatagramTransport NOOP_VOICE_TRANSPORT = new DatagramTransport() {
        @Override
        public boolean send(byte[] data) {
            return false;
        }

        @Override
        public void setIncomingHandler(Consumer<byte[]> handler) {
            // Packets arriving while no connection owns voice go nowhere.
        }

        @Override
        public CompletableFuture<Void> open() {
            return CompletableFuture.completedFuture(null);
        }

        @Override
        public void close() {
        }
    };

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
            releaseVoiceForwarder(currentVoice, activeVoiceTransport);
        }
        if (activeVoiceTransport instanceof E4mcVoiceChannel) {
            activeVoiceTransport.close();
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
