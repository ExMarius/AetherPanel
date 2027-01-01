package com.aetherpanel.community;

import java.util.concurrent.CompletableFuture;
import java.util.function.Consumer;

/**
 * A datagram pipe for voice traffic: whole packets in and out, best-effort.
 * Two implementations exist: {@link DatagramChannel} over a WebRTC data
 * channel (preferred, lowest latency), and {@link E4mcVoiceChannel} over a
 * framed stream through the e4mc relay tunnel (used when no direct WebRTC
 * path exists, so voice works even when the game itself rides the relay).
 */
interface DatagramTransport extends AutoCloseable {
    /** Sends one datagram; {@code false} means it was dropped (voice tolerates). */
    boolean send(byte[] data);

    /** Registers the receiver for incoming datagrams. */
    void setIncomingHandler(Consumer<byte[]> handler);

    /** Completes when the transport is ready to carry packets. */
    CompletableFuture<Void> open();

    @Override
    void close();
}
