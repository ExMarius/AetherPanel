package com.aetherpanel.community;

import dev.kastle.webrtc.CreateSessionDescriptionObserver;
import dev.kastle.webrtc.PeerConnectionObserver;
import dev.kastle.webrtc.RTCDataChannel;
import dev.kastle.webrtc.RTCDataChannelBuffer;
import dev.kastle.webrtc.RTCDataChannelInit;
import dev.kastle.webrtc.RTCDataChannelObserver;
import dev.kastle.webrtc.RTCDataChannelState;
import dev.kastle.webrtc.RTCIceCandidate;
import dev.kastle.webrtc.RTCIceConnectionState;
import dev.kastle.webrtc.RTCOfferOptions;
import dev.kastle.webrtc.RTCPeerConnection;
import dev.kastle.webrtc.RTCPeerConnectionState;
import dev.kastle.webrtc.RTCSdpType;
import dev.kastle.webrtc.RTCSessionDescription;
import dev.kastle.webrtc.SetSessionDescriptionObserver;
import com.google.gson.JsonArray;
import org.junit.jupiter.api.Assertions;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;

import java.io.IOException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.WebSocket;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.SplittableRandom;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionStage;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Java offerer against the Rust answerer in interop/rust-peer, through a local Nostr relay.
 *
 * <p>Runs only when AETHER_INTEROP_RELAY and AETHER_INTEROP_PEER_FILE are set (see
 * .github/workflows/webrtc-interop.yml); otherwise it is skipped. Signaling uses the
 * production NostrProtocol messages and NIP-44 encryption. The data channel must echo
 * every message back byte for byte, in both directions.
 */
class WebRtcInteropTest {
    private static final long OPEN_TIMEOUT_SECONDS = 60;
    private static final long ECHO_TIMEOUT_SECONDS = 90;

    @Test
    void javaOffererEchoesThroughRustAnswererOverRelay() throws Exception {
        String relayUrl = System.getenv("AETHER_INTEROP_RELAY");
        String peerFile = System.getenv("AETHER_INTEROP_PEER_FILE");
        Assumptions.assumeTrue(relayUrl != null && !relayUrl.isBlank()
                && peerFile != null && !peerFile.isBlank(), "interop relay and peer file are not set");

        String peer = awaitPeerKey(Path.of(peerFile));
        NostrProtocol.Identity identity = NostrProtocol.newIdentity();
        try (Relay relay = new Relay(relayUrl, identity)) {
            Stats first = runRound(relay, identity, peer, "round-1", roundOne());
            Stats second = runRound(relay, identity, peer, "round-2 (reconnect)", roundTwo());
            System.out.println("INTEROP " + first);
            System.out.println("INTEROP " + second);
        }
    }

    record Stats(String label, long openMillis, long echoMillis, long bytesEachWay, long closeMillis) {
        @Override
        public String toString() {
            return label + ": open=" + openMillis + "ms echo=" + echoMillis + "ms bytes_each_way="
                    + bytesEachWay + " close=" + closeMillis + "ms";
        }
    }

    private static Stats runRound(Relay relay, NostrProtocol.Identity identity, String peer, String label,
                                  List<byte[]> messages) throws Exception {
        OffererSession session = new OffererSession(relay, identity, peer, NostrProtocol.newSession());
        long started = System.nanoTime();
        try {
            session.start();
            session.awaitOpen(OPEN_TIMEOUT_SECONDS);
            long opened = System.nanoTime();

            long bytes = 0;
            for (byte[] message : messages) {
                session.send(message);
                bytes += message.length;
            }
            for (int i = 0; i < messages.size(); i++) {
                byte[] echoed = session.echoes.poll(ECHO_TIMEOUT_SECONDS, TimeUnit.SECONDS);
                Assertions.assertNotNull(echoed, label + ": no echo for message " + i + " of " + messages.size()
                        + "; failure=" + session.failure.get());
                byte[] expected = messages.get(i);
                Assertions.assertTrue(Arrays.equals(expected, echoed), label + ": message " + i
                        + " differs (expected " + expected.length + " bytes, got " + echoed.length + ")");
            }
            long echoed = System.nanoTime();

            long closeStarted = System.nanoTime();
            session.close();
            long closeMillis = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - closeStarted);
            Assertions.assertTrue(closeMillis < 10_000, label + ": close took " + closeMillis + " ms");
            return new Stats(label, TimeUnit.NANOSECONDS.toMillis(opened - started),
                    TimeUnit.NANOSECONDS.toMillis(echoed - opened), bytes, closeMillis);
        } finally {
            session.close();
        }
    }

    /** Round 1: small, medium and a 4 MiB stream in 16 KiB messages, then one 65000-byte message. */
    private static List<byte[]> roundOne() {
        List<byte[]> messages = new ArrayList<>();
        messages.add(pattern(1, 1));
        messages.add(pattern(1000, 2));
        for (int i = 0; i < 256; i++) {
            messages.add(pattern(16 * 1024, 100 + i));
        }
        messages.add(pattern(65_000, 999));
        return messages;
    }

    private static List<byte[]> roundTwo() {
        List<byte[]> messages = new ArrayList<>();
        messages.add(pattern(7, 3));
        for (int i = 0; i < 4; i++) {
            messages.add(pattern(65_000, 500 + i));
        }
        return messages;
    }

    private static byte[] pattern(int size, int seed) {
        byte[] bytes = new byte[size];
        new SplittableRandom(seed).nextBytes(bytes);
        return bytes;
    }

    private static String awaitPeerKey(Path file) throws Exception {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(90);
        while (System.nanoTime() < deadline) {
            if (Files.exists(file)) {
                String key = Files.readString(file, StandardCharsets.UTF_8).trim();
                if (key.matches("[0-9a-f]{64}")) {
                    return key;
                }
            }
            Thread.sleep(500);
        }
        Assertions.fail("Rust peer did not publish its key to " + file);
        return null;
    }

    private static Thread daemon(String name, Runnable task) {
        Thread thread = new Thread(task, name);
        thread.setDaemon(true);
        return thread;
    }

    /** Minimal relay client: one subscription for our own inbox, events dispatched by session. */
    private static final class Relay implements AutoCloseable {
        private final NostrProtocol.Identity identity;
        private final WebSocket socket;
        private final LinkedBlockingQueue<String> frames = new LinkedBlockingQueue<>();
        private final ConcurrentHashMap<String, BlockingQueue<NostrProtocol.Message>> inboxes =
                new ConcurrentHashMap<>();
        private final StringBuilder fragment = new StringBuilder();
        private final Thread dispatcher;

        Relay(String url, NostrProtocol.Identity identity) throws Exception {
            this.identity = identity;
            this.socket = HttpClient.newHttpClient().newWebSocketBuilder().buildAsync(URI.create(url),
                    new WebSocket.Listener() {
                        @Override
                        public CompletionStage<?> onText(WebSocket webSocket, CharSequence data, boolean last) {
                            fragment.append(data);
                            if (last) {
                                frames.add(fragment.toString());
                                fragment.setLength(0);
                            }
                            webSocket.request(1);
                            return null;
                        }
                    }).get(15, TimeUnit.SECONDS);
            int kind = NostrProtocol.kindForTopic(NostrProtocol.selfTopic(identity.publicKey()));
            send("[\"REQ\",\"inbox\",{\"kinds\":[" + kind + "],\"#p\":[\"" + identity.publicKey() + "\"]}]");
            this.dispatcher = daemon("interop-relay-dispatch", this::dispatch);
            dispatcher.start();
        }

        void send(String json) {
            socket.sendText(json, true).join();
        }

        BlockingQueue<NostrProtocol.Message> inboxFor(String session) {
            return inboxes.computeIfAbsent(session, key -> new LinkedBlockingQueue<>());
        }

        private void dispatch() {
            try {
                while (!Thread.currentThread().isInterrupted()) {
                    JsonArray array = com.google.gson.JsonParser.parseString(frames.take()).getAsJsonArray();
                    if (!"EVENT".equals(array.get(0).getAsString())) {
                        continue;
                    }
                    try {
                        NostrProtocol.Event event = NostrProtocol.parseEvent(array.get(2).toString());
                        String plaintext = NostrProtocol.decryptDirect(identity, event);
                        NostrProtocol.Message message = NostrProtocol.Message.fromJson(plaintext);
                        inboxFor(message.session()).add(message);
                    } catch (RuntimeException ignored) {
                        // Not addressed to this test session or not a valid message.
                    }
                }
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
        }

        @Override
        public void close() {
            dispatcher.interrupt();
            try {
                socket.sendClose(WebSocket.NORMAL_CLOSURE, "done").join();
            } catch (RuntimeException ignored) {
                // The relay may already be gone.
            }
        }
    }

    /** One offer/answer exchange with the Rust peer, then an echo check on its data channel. */
    private static final class OffererSession implements PeerConnectionObserver {
        private final Relay relay;
        private final NostrProtocol.Identity identity;
        private final String peer;
        private final String session;
        private final ExecutorService publisher = Executors.newSingleThreadExecutor(
                runnable -> daemon("interop-publish", runnable));
        private final List<RTCIceCandidate> pendingCandidates = new ArrayList<>();
        private final CountDownLatch open = new CountDownLatch(1);
        private final AtomicBoolean closed = new AtomicBoolean();
        private final AtomicReference<String> failure = new AtomicReference<>();
        final BlockingQueue<byte[]> echoes = new LinkedBlockingQueue<>();
        private boolean offerSent;
        private RTCPeerConnection connection;
        private RTCDataChannel channel;

        OffererSession(Relay relay, NostrProtocol.Identity identity, String peer, String session) {
            this.relay = relay;
            this.identity = identity;
            this.peer = peer;
            this.session = session;
        }

        void start() throws IOException {
            connection = WebRtcRuntime.createPeer(this);
            RTCDataChannelInit init = new RTCDataChannelInit();
            init.ordered = true;
            channel = connection.createDataChannel("interop", init);
            channel.registerObserver(new RTCDataChannelObserver() {
                @Override
                public void onBufferedAmountChange(long previousAmount) {
                }

                @Override
                public void onStateChange() {
                    if (channel.getState() == RTCDataChannelState.OPEN) {
                        open.countDown();
                    }
                }

                @Override
                public void onMessage(RTCDataChannelBuffer buffer) {
                    ByteBuffer data = buffer.data.duplicate();
                    byte[] bytes = new byte[data.remaining()];
                    data.get(bytes);
                    echoes.add(bytes);
                }
            });
            Thread pump = daemon("interop-signals", this::pumpSignals);
            pump.start();
            connection.createOffer(new RTCOfferOptions(), new CreateSessionDescriptionObserver() {
                @Override
                public void onSuccess(RTCSessionDescription description) {
                    connection.setLocalDescription(description, new SetSessionDescriptionObserver() {
                        @Override
                        public void onSuccess() {
                            offerReady(description.sdp);
                        }

                        @Override
                        public void onFailure(String error) {
                            fail("set local offer: " + error);
                        }
                    });
                }

                @Override
                public void onFailure(String error) {
                    fail("create offer: " + error);
                }
            });
        }

        private void offerReady(String sdp) {
            synchronized (this) {
                publisher.submit(() -> publish(NostrProtocol.Message.description("offer",
                        identity.publicKey(), peer, session, "offer", sdp)));
                offerSent = true;
                for (RTCIceCandidate candidate : pendingCandidates) {
                    publisher.submit(() -> publishCandidate(candidate));
                }
                pendingCandidates.clear();
            }
        }

        private void publishCandidate(RTCIceCandidate candidate) {
            publish(NostrProtocol.Message.ice("candidate", identity.publicKey(), peer, session,
                    candidate.sdp, candidate.sdpMid, candidate.sdpMLineIndex, candidate.serverUrl));
        }

        private void publish(NostrProtocol.Message message) {
            try {
                NostrProtocol.Event event = NostrProtocol.signDirect(identity,
                        NostrProtocol.selfTopic(peer), peer, message.toJsonString());
                relay.send("[\"EVENT\"," + event.toJson() + "]");
            } catch (RuntimeException e) {
                fail("publish " + message.type() + ": " + e.getMessage());
            }
        }

        /** Handles the answer and the peer's candidates, in relay order. */
        private void pumpSignals() {
            try {
                BlockingQueue<NostrProtocol.Message> inbox = relay.inboxFor(session);
                while (!closed.get()) {
                    NostrProtocol.Message message = inbox.poll(200, TimeUnit.MILLISECONDS);
                    if (message == null) {
                        continue;
                    }
                    if ("answer".equals(message.type()) && message.sdp() != null) {
                        setRemoteAnswer(message.sdp());
                    } else if ("candidate".equals(message.type()) && message.candidate() != null) {
                        connection.addIceCandidate(new RTCIceCandidate(message.sdpMid(),
                                message.sdpMLineIndex(), message.candidate(), message.serverUrl()));
                    } else if ("candidates".equals(message.type()) && message.candidates() != null) {
                        for (NostrProtocol.Message.IceCandidate entry : message.candidates()) {
                            connection.addIceCandidate(new RTCIceCandidate(entry.sdpMid(),
                                    entry.sdpMLineIndex(), entry.candidate(), entry.serverUrl()));
                        }
                    }
                }
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            } catch (RuntimeException e) {
                fail("signals: " + e.getMessage());
            }
        }

        private void setRemoteAnswer(String sdp) {
            CompletableFuture<Void> done = new CompletableFuture<>();
            connection.setRemoteDescription(new RTCSessionDescription(RTCSdpType.ANSWER, sdp),
                    new SetSessionDescriptionObserver() {
                        @Override
                        public void onSuccess() {
                            done.complete(null);
                        }

                        @Override
                        public void onFailure(String error) {
                            done.completeExceptionally(new IOException("set remote answer: " + error));
                        }
                    });
            done.join();
        }

        void awaitOpen(long seconds) throws InterruptedException {
            long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds);
            while (open.getCount() > 0) {
                if (failure.get() != null) {
                    Assertions.fail("WebRTC failed before the channel opened: " + failure.get());
                }
                if (System.nanoTime() > deadline) {
                    Assertions.fail("data channel did not open within " + seconds + " s");
                }
                open.await(100, TimeUnit.MILLISECONDS);
            }
        }

        void send(byte[] message) throws Exception {
            channel.send(new RTCDataChannelBuffer(ByteBuffer.wrap(message), true));
        }

        private void fail(String reason) {
            failure.compareAndSet(null, reason);
            open.countDown();
        }

        void close() {
            if (!closed.compareAndSet(false, true)) {
                return;
            }
            publisher.shutdownNow();
            if (connection != null) {
                connection.close();
            }
        }

        // PeerConnectionObserver

        @Override
        public void onIceCandidate(RTCIceCandidate candidate) {
            if (candidate == null || closed.get()) {
                return;
            }
            synchronized (this) {
                if (!offerSent) {
                    pendingCandidates.add(candidate);
                    return;
                }
                try {
                    publisher.submit(() -> publishCandidate(candidate));
                } catch (RuntimeException ignored) {
                    // Closed while gathering.
                }
            }
        }

        @Override
        public void onDataChannel(RTCDataChannel channel) {
            // The offerer creates the channel itself.
        }

        @Override
        public void onConnectionChange(RTCPeerConnectionState state) {
            if (state == RTCPeerConnectionState.FAILED) {
                fail("peer connection failed");
            }
        }

        @Override
        public void onIceConnectionChange(RTCIceConnectionState state) {
            if (state == RTCIceConnectionState.FAILED) {
                fail("ICE failed");
            }
        }
    }
}
