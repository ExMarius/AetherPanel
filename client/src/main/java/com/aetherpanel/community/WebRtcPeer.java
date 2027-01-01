package com.aetherpanel.community;

import dev.kastle.webrtc.CreateSessionDescriptionObserver;
import dev.kastle.webrtc.PeerConnectionObserver;
import dev.kastle.webrtc.RTCAnswerOptions;
import dev.kastle.webrtc.RTCDataChannel;
import dev.kastle.webrtc.RTCDataChannelInit;
import dev.kastle.webrtc.RTCIceCandidate;
import dev.kastle.webrtc.RTCIceConnectionState;
import dev.kastle.webrtc.RTCPeerConnection;
import dev.kastle.webrtc.RTCPeerConnectionState;
import dev.kastle.webrtc.RTCOfferOptions;
import dev.kastle.webrtc.RTCSessionDescription;
import dev.kastle.webrtc.RTCSdpType;
import dev.kastle.webrtc.SetSessionDescriptionObserver;

import java.io.IOException;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** One WebRTC peer connection and its Nostr signaling callbacks. */
final class WebRtcPeer implements AutoCloseable {
    private static final Logger LOGGER = LoggerFactory.getLogger(WebRtcPeer.class);

    interface Listener {
        void onSignal(NostrProtocol.Message message);

        void onOpen(DataChannelBridge bridge);

        /** The optional voice datagram channel opened. Hosts may ignore it. */
        default void onVoiceChannel(DatagramChannel channel) {
            channel.close();
        }

        void onError(Throwable error);
    }

    private static final int MAX_PENDING_CANDIDATES = 256;

    private final String localKey;
    private final String remoteKey;
    private final String session;
    private final boolean initiator;
    private final Listener listener;
    private final RTCPeerConnection connection;
    private final ExecutorService callbacks;
    /** TURN relay candidates are held back this long (both directions) so
     *  ICE nominates a direct host/srflx pair whenever one works. Relay
     *  pairs add a geographic detour (high ping) and a hard dependency on a
     *  free public TURN server staying alive; direct pairs feel like a
     *  normal server connection. Relay still connects after the delay when
     *  no direct pair exists. */
    private static final long RELAY_CANDIDATE_DELAY_MS = 2_500;
    /** How long ICE may stay DISCONNECTED before the leg is declared dead:
     *  transient disconnects during pair switching recover in well under
     *  this; sustained ones mean the selected pair (often a dying TURN
     *  allocation) is gone and the join should restart instead of hanging. */
    private static final long ICE_DISCONNECTED_GRACE_MS = 6_000;
    private final java.util.concurrent.atomic.AtomicInteger iceGeneration = new java.util.concurrent.atomic.AtomicInteger();
    private volatile RTCIceConnectionState iceState;
    private final Object candidateLock = new Object();
    private final List<NostrProtocol.Message> pendingCandidates = new ArrayList<>();
    /** Outgoing ICE candidates are published batched (one event per burst):
     *  per-candidate events flooded relays into rate-limit bans in the field. */
    private static final long CANDIDATE_BATCH_MS = 400;
    private static final int CANDIDATE_BATCH_MAX = 16;
    private final Object outgoingCandidateLock = new Object();
    private final List<NostrProtocol.Message.IceCandidate> outgoingCandidates = new ArrayList<>();
    private final Set<String> outgoingCandidateKeys = new HashSet<>();
    private final AtomicBoolean candidateFlushScheduled = new AtomicBoolean();
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean errorReported = new AtomicBoolean();
    private volatile boolean remoteDescriptionSet;
    private volatile DataChannelBridge bridge;

    /** Total game payload bytes on the game channel, both directions. */
    public long totalGameBytes() {
        DataChannelBridge current = bridge;
        return current == null ? 0 : current.totalBytes();
    }

    /** Wall-clock time of the last game bytes on the game channel, or 0 if none yet. */
    public long lastGameActivityMillis() {
        DataChannelBridge current = bridge;
        return current == null ? 0 : current.lastActivityMillis();
    }
    private volatile DatagramChannel voiceBridge;

    WebRtcPeer(String localKey, String remoteKey, String session, boolean initiator,
               Listener listener) throws IOException {
        this.localKey = localKey;
        this.remoteKey = remoteKey;
        this.session = session;
        this.initiator = initiator;
        this.listener = listener;
        this.callbacks = Executors.newSingleThreadExecutor(runnable -> {
            Thread thread = new Thread(runnable, "aether-webrtc-callbacks");
            thread.setDaemon(true);
            return thread;
        });
        RTCPeerConnection created = null;
        try {
            created = WebRtcRuntime.createPeer(new Observer());
            this.connection = created;
            if (initiator) {
                RTCDataChannelInit init = new RTCDataChannelInit();
                init.ordered = true;
                init.protocol = "aetherpanel-v1";
                setChannel(created.createDataChannel("aetherpanel", init));
                // Voice datagrams ride a second, unordered channel with no
                // retransmits: a lost packet is dropped, never delivered late,
                // exactly like the UDP traffic Simple Voice Chat expects.
                // Reliable delivery here only turns packet loss into lag.
                RTCDataChannelInit voiceInit = new RTCDataChannelInit();
                voiceInit.ordered = false;
                voiceInit.maxRetransmits = 0;
                voiceInit.protocol = "aetherpanel-voice-v1";
                setVoiceChannel(created.createDataChannel("aether-voice", voiceInit));
            }
        } catch (IOException | RuntimeException e) {
            if (created != null) {
                created.close();
            }
            callbacks.shutdownNow();
            throw e;
        }
    }

    void startOffer() {
        if (closed.get() || !initiator) {
            return;
        }
        try {
            connection.createOffer(new RTCOfferOptions(), new CreateSessionDescriptionObserver() {
                @Override
                public void onSuccess(RTCSessionDescription description) {
                    setLocal(description, "offer");
                }

                @Override
                public void onFailure(String error) {
                    reportError(new IOException("WebRTC offer failed: " + error));
                }
            });
        } catch (RuntimeException e) {
            reportError(e);
        }
    }

    void setRemoteDescription(String type, String sdp) {
        if (closed.get() || sdp == null || !("offer".equals(type) || "answer".equals(type))) {
            return;
        }
        try {
            RTCSdpType sdpType = "answer".equals(type) ? RTCSdpType.ANSWER : RTCSdpType.OFFER;
            connection.setRemoteDescription(new RTCSessionDescription(sdpType, sdp),
                    new SetSessionDescriptionObserver() {
                        @Override
                        public void onSuccess() {
                            List<NostrProtocol.Message> candidates;
                            synchronized (candidateLock) {
                                remoteDescriptionSet = true;
                                candidates = List.copyOf(pendingCandidates);
                                pendingCandidates.clear();
                            }
                            for (NostrProtocol.Message candidate : candidates) {
                                addCandidateNow(candidate);
                            }
                            if (!initiator) {
                                createAnswer();
                            }
                        }

                        @Override
                        public void onFailure(String error) {
                            reportError(new IOException("Cannot set remote WebRTC description: " + error));
                        }
                    });
        } catch (RuntimeException e) {
            reportError(e);
        }
    }

    void addCandidate(NostrProtocol.Message message) {
        if (closed.get() || message == null || message.candidate() == null) {
            return;
        }
        synchronized (candidateLock) {
            if (!remoteDescriptionSet) {
                if (pendingCandidates.size() < MAX_PENDING_CANDIDATES) {
                    pendingCandidates.add(message);
                }
                return;
            }
        }
        addCandidateNow(message);
    }

    private void addCandidateNow(NostrProtocol.Message message) {
        addCandidateNow(message, true);
    }

    private void addCandidateNow(NostrProtocol.Message message, boolean applyRelayDelay) {
        if (closed.get()) {
            return;
        }
        if (applyRelayDelay && message.candidate() != null && message.candidate().contains("typ relay")) {
            // Delayed propagation: see RELAY_CANDIDATE_DELAY_MS.
            java.util.concurrent.CompletableFuture.delayedExecutor(RELAY_CANDIDATE_DELAY_MS,
                    java.util.concurrent.TimeUnit.MILLISECONDS).execute(() -> addCandidateNow(message, false));
            return;
        }
        try {
            LOGGER.info("WebRTC remote candidate: {}", candidateType(message.candidate()));
            int index = message.sdpMLineIndex() == null ? 0 : message.sdpMLineIndex();
            String serverUrl = message.serverUrl();
            if ((serverUrl == null || serverUrl.isEmpty()) && message.candidate().contains("typ relay")) {
                // The Rust bridge cannot send a serverUrl (its candidate type
                // has none). libwebrtc needs it to bind a relay candidate to a
                // TURN allocation; with one effective TURN url that binding is
                // unambiguous. Without it, relay pairs may never be checked.
                serverUrl = WebRtcRuntime.effectiveTurnUrl();
            }
            connection.addIceCandidate(new RTCIceCandidate(message.sdpMid(), index,
                    message.candidate(), serverUrl));
        } catch (RuntimeException e) {
            reportError(e);
        }
    }

    private void createAnswer() {
        if (closed.get() || initiator) {
            return;
        }
        try {
            connection.createAnswer(new RTCAnswerOptions(), new CreateSessionDescriptionObserver() {
                @Override
                public void onSuccess(RTCSessionDescription description) {
                    setLocal(description, "answer");
                }

                @Override
                public void onFailure(String error) {
                    reportError(new IOException("WebRTC answer failed: " + error));
                }
            });
        } catch (RuntimeException e) {
            reportError(e);
        }
    }

    private void setLocal(RTCSessionDescription description, String type) {
        if (closed.get()) {
            return;
        }
        try {
            connection.setLocalDescription(description, new SetSessionDescriptionObserver() {
                @Override
                public void onSuccess() {
                    send(NostrProtocol.Message.description(type, localKey, remoteKey,
                            session, type, description.sdp));
                }

                @Override
                public void onFailure(String error) {
                    reportError(new IOException("Cannot set local WebRTC description: " + error));
                }
            });
        } catch (RuntimeException e) {
            reportError(e);
        }
    }

    private void setChannel(RTCDataChannel channel) {
        if (closed.get() || channel == null) {
            return;
        }
        if (bridge != null) {
            channel.close();
            return;
        }
        DataChannelBridge created = new DataChannelBridge(channel);
        bridge = created;
        created.open().whenComplete((ignored, error) -> callbacks.execute(() -> {
            if (closed.get()) {
                created.close();
                return;
            }
            if (error != null) {
                reportError(error);
            } else {
                try {
                    listener.onOpen(created);
                } catch (RuntimeException e) {
                    reportError(e);
                }
            }
        }));
    }

    /** The outgoing voice channel created at construction (null when answering). */
    DatagramChannel voiceChannel() {
        return voiceBridge;
    }

    private void setVoiceChannel(RTCDataChannel channel) {
        if (closed.get() || channel == null) {
            return;
        }
        if (voiceBridge != null) {
            channel.close();
            return;
        }
        DatagramChannel createdVoice = new DatagramChannel(channel);
        voiceBridge = createdVoice;
        // Voice is optional: a voice channel that never opens must not fail
        // the game connection, so errors are only logged here.
        createdVoice.open().whenComplete((ignored, error) -> callbacks.execute(() -> {
            if (closed.get()) {
                createdVoice.close();
                return;
            }
            if (error != null) {
                LOGGER.warn("Voice channel could not open for session " + session + ": " + error);
            } else {
                try {
                    listener.onVoiceChannel(createdVoice);
                } catch (RuntimeException e) {
                    LOGGER.warn("Voice channel listener failed for session " + session, e);
                    createdVoice.close();
                }
            }
        }));
    }

    private void bufferOutgoingCandidate(NostrProtocol.Message message) {
        boolean scheduleFlush = false;
        boolean flushNow = false;
        synchronized (outgoingCandidateLock) {
            String key = message.candidate() + "|" + message.sdpMid() + "|" + message.sdpMLineIndex();
            if (!outgoingCandidateKeys.add(key)) {
                return;
            }
            outgoingCandidates.add(new NostrProtocol.Message.IceCandidate(message.candidate(),
                    message.sdpMid(), message.sdpMLineIndex(), message.serverUrl()));
            scheduleFlush = outgoingCandidates.size() == 1;
            flushNow = outgoingCandidates.size() >= CANDIDATE_BATCH_MAX;
        }
        if (flushNow) {
            flushOutgoingCandidates();
            return;
        }
        if (scheduleFlush && candidateFlushScheduled.compareAndSet(false, true)) {
            java.util.concurrent.CompletableFuture.delayedExecutor(CANDIDATE_BATCH_MS,
                    java.util.concurrent.TimeUnit.MILLISECONDS).execute(() -> {
                candidateFlushScheduled.set(false);
                flushOutgoingCandidates();
            });
        }
    }

    private void flushOutgoingCandidates() {
        List<NostrProtocol.Message.IceCandidate> batch;
        synchronized (outgoingCandidateLock) {
            if (outgoingCandidates.isEmpty()) {
                return;
            }
            batch = List.copyOf(outgoingCandidates);
            outgoingCandidates.clear();
            outgoingCandidateKeys.clear();
        }
        send(NostrProtocol.Message.iceBatch(localKey, remoteKey, session, batch));
    }

    private void send(NostrProtocol.Message message) {
        if (closed.get()) {
            return;
        }
        try {
            listener.onSignal(message);
        } catch (RuntimeException e) {
            reportError(e);
        }
    }

    private void reportError(Throwable error) {
        if (closed.get() || !errorReported.compareAndSet(false, true)) {
            return;
        }
        LOGGER.warn("WebRTC peer error for session " + session, error);
        callbacks.execute(() -> {
            if (!closed.get()) {
                listener.onError(error);
            }
        });
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        DataChannelBridge currentBridge = bridge;
        if (currentBridge != null) {
            currentBridge.close();
        }
        DatagramChannel currentVoice = voiceBridge;
        if (currentVoice != null) {
            currentVoice.close();
        }
        synchronized (candidateLock) {
            pendingCandidates.clear();
        }
        synchronized (outgoingCandidateLock) {
            outgoingCandidates.clear();
            outgoingCandidateKeys.clear();
        }
        // RTCPeerConnection.close() must not run on a libwebrtc observer thread.
        Thread.ofVirtual().name("aether-webrtc-close").start(() -> {
            try {
                connection.close();
            } catch (RuntimeException ignored) {
            } finally {
                callbacks.shutdown();
            }
        });
    }

    /** The candidate type only (host, srflx, prflx, relay). Addresses are never logged. */
    static String candidateType(String sdp) {
        if (sdp == null) {
            return "unknown";
        }
        String[] tokens = sdp.trim().split("\\s+");
        for (int i = 0; i + 1 < tokens.length; i++) {
            if ("typ".equals(tokens[i])) {
                return tokens[i + 1];
            }
        }
        return "unknown";
    }

    private final class Observer implements PeerConnectionObserver {
        @Override
        public void onIceCandidate(RTCIceCandidate candidate) {
            if (candidate != null) {
                LOGGER.info("WebRTC local candidate: {}", candidateType(candidate.sdp));
            }
            if (closed.get()) {
                return;
            }
            if (candidate == null) {
                // End of candidates: publish the buffered burst right away.
                flushOutgoingCandidates();
                return;
            }
            NostrProtocol.Message outgoing = NostrProtocol.Message.ice("candidate", localKey, remoteKey, session,
                    candidate.sdp, candidate.sdpMid, candidate.sdpMLineIndex, candidate.serverUrl);
            if (candidate.sdp != null && candidate.sdp.contains("typ relay")) {
                // Delayed propagation: see RELAY_CANDIDATE_DELAY_MS.
                java.util.concurrent.CompletableFuture.delayedExecutor(RELAY_CANDIDATE_DELAY_MS,
                        java.util.concurrent.TimeUnit.MILLISECONDS).execute(() -> {
                    if (!closed.get()) {
                        bufferOutgoingCandidate(outgoing);
                    }
                });
            } else {
                bufferOutgoingCandidate(outgoing);
            }
        }

        @Override
        public void onDataChannel(RTCDataChannel channel) {
            if (closed.get() || initiator) {
                if (channel != null) {
                    channel.close();
                }
                return;
            }
            setChannel(channel);
        }

        @Override
        public void onConnectionChange(RTCPeerConnectionState state) {
            if (state == RTCPeerConnectionState.FAILED || state == RTCPeerConnectionState.CLOSED) {
                reportError(new IOException("WebRTC connection " + state.name().toLowerCase()));
            }
        }

        @Override
        public void onIceConnectionChange(RTCIceConnectionState state) {
            LOGGER.info("WebRTC ICE {}", state.name().toLowerCase());
            iceState = state;
            int generation = iceGeneration.incrementAndGet();
            if (state == RTCIceConnectionState.FAILED) {
                reportError(new IOException("Direct connection failed: the two networks could not reach "
                        + "each other (direct and relay both failed)"));
            } else if (state == RTCIceConnectionState.CLOSED) {
                reportError(new IOException("WebRTC ICE closed"));
            } else if (state == RTCIceConnectionState.DISCONNECTED) {
                java.util.concurrent.CompletableFuture.delayedExecutor(ICE_DISCONNECTED_GRACE_MS,
                        java.util.concurrent.TimeUnit.MILLISECONDS).execute(() -> {
                    if (!closed.get() && iceState == RTCIceConnectionState.DISCONNECTED
                            && iceGeneration.get() == generation) {
                        reportError(new IOException("WebRTC ICE disconnected"));
                    }
                });
            }
        }
    }
}
