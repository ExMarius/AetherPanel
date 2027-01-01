package com.aetherpanel.community;

import dev.kastle.webrtc.RTCDataChannel;
import dev.kastle.webrtc.RTCDataChannelBuffer;
import dev.kastle.webrtc.RTCDataChannelObserver;
import dev.kastle.webrtc.RTCDataChannelState;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.ArrayDeque;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/**
 * Adapts one WebRTC data channel used as a datagram pipe (voice): whole
 * packets in and out, no stream framing and no attachment handshake. Unlike
 * {@link DataChannelBridge} this is best-effort by design — a failed send
 * simply drops the packet, which voice tolerates. Packets sent before the
 * channel opens are buffered (bounded), so a voice client's first
 * authentication packet is not lost just because it raced the channel open.
 */
final class DatagramChannel implements DatagramTransport {
    private static final int MAX_PENDING = 32;

    private final RTCDataChannel channel;
    private final AtomicBoolean closed = new AtomicBoolean();
    private final CompletableFuture<Void> open = new CompletableFuture<>();
    private final Object sendLock = new Object();
    private final ArrayDeque<byte[]> pending = new ArrayDeque<>();
    private volatile boolean channelOpen;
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
                    flushPending();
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
            flushPending();
        } else if (state == RTCDataChannelState.CLOSED || state == RTCDataChannelState.CLOSING) {
            open.completeExceptionally(new IOException("Voice data channel is closed"));
        }
    }

    @Override
    public CompletableFuture<Void> open() {
        return open;
    }

    /** Registers the packet receiver. Packets arriving before this are dropped. */
    @Override
    public void setIncomingHandler(Consumer<byte[]> handler) {
        incoming = handler;
    }

    /** Sends one datagram, buffering it while the channel is still opening. */
    @Override
    public boolean send(byte[] data) {
        if (closed.get()) {
            return false;
        }
        synchronized (sendLock) {
            if (!channelOpen) {
                if (pending.size() < MAX_PENDING) {
                    pending.addLast(data);
                }
                return true;
            }
            return sendNow(data);
        }
    }

    private void flushPending() {
        synchronized (sendLock) {
            channelOpen = true;
            byte[] next;
            while ((next = pending.pollFirst()) != null) {
                sendNow(next);
            }
        }
    }

    private boolean sendNow(byte[] data) {
        try {
            channel.send(new RTCDataChannelBuffer(ByteBuffer.wrap(data), true));
            return true;
        } catch (Exception e) {
            return false;
        }
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        synchronized (sendLock) {
            pending.clear();
        }
        try {
            channel.close();
        } catch (RuntimeException ignored) {
        }
    }
}
