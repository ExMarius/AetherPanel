package com.aetherpanel.community;

import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/** Hosts one integrated Minecraft world through the in-mod community transport. */
final class CommunityHost implements AutoCloseable {
    private static final int MAX_PENDING_CANDIDATES = 256;

    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final String name;
    private final int port;
    private final String instanceId = NostrProtocol.newSession();
    private final Map<String, HostPeer> peers = new ConcurrentHashMap<>();
    private final Map<String, List<NostrProtocol.Message>> pendingCandidates = new ConcurrentHashMap<>();
    private final Consumer<String> errorListener;
    private final ScheduledExecutorService scheduler;
    private final AtomicBoolean started = new AtomicBoolean();
    private volatile boolean closed;

    CommunityHost(NostrProtocol.Identity identity, NostrRelay relay, String name, int port,
                  Consumer<String> errorListener) {
        this.identity = identity;
        this.relay = relay;
        this.name = name;
        this.port = port;
        this.errorListener = errorListener;
        this.scheduler = Executors.newSingleThreadScheduledExecutor(runnable -> {
            Thread thread = new Thread(runnable, "aether-community-announce");
            thread.setDaemon(true);
            return thread;
        });
    }

    /** Starts announcements after the host has been installed in the client. */
    void start() {
        if (closed || !started.compareAndSet(false, true)) {
            return;
        }
        announceSafely();
        scheduler.scheduleAtFixedRate(this::announceSafely, 10, 10, TimeUnit.SECONDS);
    }

    String instanceId() {
        return instanceId;
    }

    String hostKey() {
        return identity.publicKey();
    }

    int port() {
        return port;
    }

    private void announceSafely() {
        try {
            announce();
        } catch (RuntimeException e) {
            errorListener.accept("Could not announce the community world: " + rootMessage(e));
        }
    }

    private void announce() {
        if (closed) {
            return;
        }
        NostrProtocol.Message message = NostrProtocol.Message.announce(
                identity.publicKey(), instanceId, name, port);
        relay.publish(NostrProtocol.sign(identity, NostrProtocol.rootTopic(), message.toJsonString()));
    }

    void handleSignal(NostrProtocol.Message message) {
        if (closed || message == null || identity.publicKey().equals(message.from())
                || message.to() == null || !identity.publicKey().equals(message.to())
                || message.session() == null || message.session().isBlank()) {
            return;
        }
        String key = message.from() + ":" + message.session();
        switch (message.type()) {
            case "offer" -> handleOffer(message, key);
            case "candidate" -> handleCandidate(message, key);
            case "candidates" -> {
                if (message.candidates() != null) {
                    for (NostrProtocol.Message.IceCandidate entry : message.candidates()) {
                        handleCandidate(NostrProtocol.Message.ice("candidate",
                                message.from(), message.to(), message.session(), entry.candidate(),
                                entry.sdpMid(),
                                entry.sdpMLineIndex() == null ? 0 : entry.sdpMLineIndex(),
                                entry.serverUrl()), key);
                    }
                }
            }
            case "bye" -> removePeer(key);
            default -> {
                // Discovery and other message types are handled elsewhere.
            }
        }
    }

    private void handleOffer(NostrProtocol.Message message, String key) {
        if (message.sdp() == null || peers.containsKey(key)) {
            return;
        }
        try {
            WebRtcPeer peer = new WebRtcPeer(identity.publicKey(), message.from(), message.session(),
                    false, new WebRtcPeer.Listener() {
                @Override
                public void onSignal(NostrProtocol.Message outgoing) {
                    send(outgoing);
                }

                @Override
                public void onOpen(DataChannelBridge bridge) {
                    connectLocalServer(key, bridge);
                }

                @Override
                public void onError(Throwable error) {
                    removePeer(key);
                    errorListener.accept("Community player disconnected: " + rootMessage(error));
                }
            });
            peers.put(key, new HostPeer(message.from(), message.session(), peer));
            List<NostrProtocol.Message> candidates = pendingCandidates.remove(key);
            if (candidates != null) {
                for (NostrProtocol.Message candidate : candidates) {
                    peer.addCandidate(candidate);
                }
            }
            peer.setRemoteDescription("offer", message.sdp());
        } catch (IOException | RuntimeException e) {
            removePeer(key);
            errorListener.accept("Cannot accept community player: " + rootMessage(e));
        }
    }

    private void handleCandidate(NostrProtocol.Message message, String key) {
        HostPeer hostPeer = peers.get(key);
        if (hostPeer != null) {
            hostPeer.peer().addCandidate(message);
            return;
        }
        List<NostrProtocol.Message> candidates = pendingCandidates.computeIfAbsent(
                key, ignored -> new CopyOnWriteArrayList<>());
        candidates.add(message);
        if (candidates.size() > MAX_PENDING_CANDIDATES) {
            pendingCandidates.remove(key);
        }
    }

    private void connectLocalServer(String key, DataChannelBridge bridge) {
        if (closed || !peers.containsKey(key)) {
            bridge.close();
            return;
        }
        Thread.ofVirtual().name("aether-host-local-server").start(() -> {
            Socket socket = null;
            try {
                IOException last = null;
                for (int attempt = 0; attempt < 5; attempt++) {
                    Socket candidate = new Socket();
                    try {
                        candidate.connect(new InetSocketAddress("127.0.0.1", port), 2000);
                        socket = candidate;
                        last = null;
                        break;
                    } catch (IOException e) {
                        last = e;
                        try {
                            candidate.close();
                        } catch (IOException ignored) {
                        }
                        Thread.sleep(250);
                    }
                }
                if (last != null || socket == null) {
                    throw last == null ? new IOException("Could not connect to the local world") : last;
                }
                bridge.attach(socket);
            } catch (IOException | RuntimeException e) {
                if (socket != null) {
                    try {
                        socket.close();
                    } catch (IOException ignored) {
                    }
                }
                bridge.close();
                removePeer(key);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                bridge.close();
                removePeer(key);
            }
        });
    }

    private void send(NostrProtocol.Message message) {
        if (closed || message.to() == null || message.to().isBlank()) {
            return;
        }
        NostrProtocol.Event event = NostrProtocol.signDirect(identity,
                NostrProtocol.selfTopic(message.to()), message.to(), message.toJsonString());
        relay.publish(event);
    }

    private void removePeer(String key) {
        if (key == null || key.isEmpty()) {
            return;
        }
        HostPeer hostPeer = peers.remove(key);
        pendingCandidates.remove(key);
        if (hostPeer != null) {
            hostPeer.peer().close();
        }
    }

    @Override
    public void close() {
        if (closed) {
            return;
        }
        for (HostPeer hostPeer : peers.values()) {
            try {
                send(NostrProtocol.Message.control("bye", identity.publicKey(),
                        hostPeer.remoteKey(), hostPeer.session()));
            } catch (RuntimeException ignored) {
            }
        }
        if (started.get()) {
            try {
                NostrProtocol.Message withdrawal = NostrProtocol.Message.control(
                        "bye", identity.publicKey(), null, instanceId);
                relay.publish(NostrProtocol.sign(identity, NostrProtocol.rootTopic(),
                        withdrawal.toJsonString()));
            } catch (RuntimeException ignored) {
                // The host is already closing; a stale entry will expire normally.
            }
        }
        closed = true;
        scheduler.shutdownNow();
        for (HostPeer hostPeer : peers.values()) {
            hostPeer.peer().close();
        }
        peers.clear();
        pendingCandidates.clear();
    }

    private record HostPeer(String remoteKey, String session, WebRtcPeer peer) {
    }

    private static String rootMessage(Throwable error) {
        if (error == null) {
            return "unknown error";
        }
        Throwable current = error;
        while (current.getCause() != null) {
            current = current.getCause();
        }
        return current.getMessage() == null ? current.toString() : current.getMessage();
    }
}
