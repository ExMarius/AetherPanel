package com.aetherpanel.community;

import dev.kastle.webrtc.RTCDataChannel;
import dev.kastle.webrtc.RTCDataChannelBuffer;
import dev.kastle.webrtc.RTCDataChannelObserver;
import dev.kastle.webrtc.RTCDataChannelState;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/**
 * Adapts one WebRTC data channel used as a datagram pipe (voice): whole
 * packets in and out, no stream framing and no attachment handshake. Unlike
 * {@link DataChannelBridge} this is best-effort by design — a failed send
 * simply drops the packet, which voice tolerates.
 */
final class DatagramChannel implements AutoCloseable {
    private final RTCDataChannel channel;
    private final AtomicBoolean closed = new AtomicBoolean();
    private final CompletableFuture<Void> open = new CompletableFuture<>();
    private volatile Consumer<byte[]> incoming;

    DatagramChannel(RTCDataChannel channel) {
        this.channel = channel;
        channel.registerObserver(new RTCDataChannelObserver() {
            @Override
            public void onBufferedAmountChange(long previousAmount) {
            }

            @Override
            public void onStateChange() {
                RTCDataChannelState state = channel.getState();
                if (state == RTCDataChannelState.OPEN) {
                    open.complete(null);
                } else if (state == RTCDataChannelState.CLOSING || state == RTCDataChannelState.CLOSED) {
                    open.completeExceptionally(new IOException("Voice data channel is closed"));
                }
            }

            @Override
            public void onMessage(RTCDataChannelBuffer buffer) {
                ByteBuffer data = buffer.data.duplicate();
                byte[] message = new byte[data.remaining()];
                data.get(message);
                Consumer<byte[]> handler = incoming;
                if (handler != null && !closed.get()) {
                    handler.accept(message);
                }
            }
        });
        RTCDataChannelState state = channel.getState();
        if (state == RTCDataChannelState.OPEN) {
            open.complete(null);
        } else if (state == RTCDataChannelState.CLOSED || state == RTCDataChannelState.CLOSING) {
            open.completeExceptionally(new IOException("Voice data channel is closed"));
        }
    }

    CompletableFuture<Void> open() {
        return open;
    }

    /** Registers the packet receiver. Packets arriving before this are dropped. */
    void setIncomingHandler(Consumer<byte[]> handler) {
        incoming = handler;
    }

    /** Sends one datagram. Returns false when the channel is gone. */
    boolean send(byte[] data) {
        if (closed.get()) {
            return false;
        }
        try {
            channel.send(new RTCDataChannelBuffer(ByteBuffer.wrap(data), true));
            return true;
        } catch (RuntimeException e) {
            return false;
        }
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        try {
            channel.close();
        } catch (RuntimeException ignored) {
        }
    }
}
