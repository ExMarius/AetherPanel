package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.fail;

/** Exercises the real native WebRTC stack without involving Minecraft or a relay. */
class WebRtcPeerIntegrationTest {
    @Test
    void connectsTwoPeersOverDataChannel() throws Exception {
        CountDownLatch opened = new CountDownLatch(2);
        AtomicReference<Throwable> failure = new AtomicReference<>();
        ExecutorService signals = Executors.newCachedThreadPool(runnable -> {
            Thread thread = new Thread(runnable, "aether-webrtc-test-signaling");
            thread.setDaemon(true);
            return thread;
        });
        PeerHarness alice = new PeerHarness("11".repeat(32), opened, failure, signals);
        PeerHarness bob = new PeerHarness("22".repeat(32), opened, failure, signals);
        alice.remote = bob;
        bob.remote = alice;
        try {
            alice.peer = new WebRtcPeer(alice.localKey, bob.localKey, "integration-session",
                    true, alice);
            bob.peer = new WebRtcPeer(bob.localKey, alice.localKey, "integration-session",
                    false, bob);
            alice.peer.startOffer();

            boolean bothOpen = opened.await(30, TimeUnit.SECONDS);
            if (!bothOpen) {
                fail("WebRTC peers did not open; error=" + failure.get());
            }
            assertNull(failure.get());
        } finally {
            if (alice.peer != null) {
                alice.peer.close();
            }
            if (bob.peer != null) {
                bob.peer.close();
            }
            signals.shutdownNow();
        }
    }

    private static final class PeerHarness implements WebRtcPeer.Listener {
        private final String localKey;
        private final CountDownLatch opened;
        private final AtomicReference<Throwable> failure;
        private final ExecutorService signals;
        private volatile PeerHarness remote;
        private volatile WebRtcPeer peer;

        private PeerHarness(String localKey, CountDownLatch opened,
                            AtomicReference<Throwable> failure, ExecutorService signals) {
            this.localKey = localKey;
            this.opened = opened;
            this.failure = failure;
            this.signals = signals;
        }

        @Override
        public void onSignal(NostrProtocol.Message message) {
            signals.execute(() -> {
                try {
                    if ("offer".equals(message.type()) || "answer".equals(message.type())) {
                        remote.peer.setRemoteDescription(message.type(), message.sdp());
                    } else if ("candidate".equals(message.type())) {
                        remote.peer.addCandidate(message);
                    } else if ("candidates".equals(message.type()) && message.candidates() != null) {
                        for (NostrProtocol.Message.IceCandidate entry : message.candidates()) {
                            remote.peer.addCandidate(NostrProtocol.Message.ice("candidate",
                                    message.from(), message.to(), message.session(), entry.candidate(),
                                    entry.sdpMid(),
                                    entry.sdpMLineIndex() == null ? 0 : entry.sdpMLineIndex(),
                                    entry.serverUrl()));
                        }
                    }
                } catch (RuntimeException e) {
                    failure.compareAndSet(null, e);
                }
            });
        }

        @Override
        public void onOpen(DataChannelBridge bridge) {
            opened.countDown();
        }

        @Override
        public void onError(Throwable error) {
            failure.compareAndSet(null, error);
        }
    }
}
