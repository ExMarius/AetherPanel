package com.aetherpanel.community;

import java.util.concurrent.CompletableFuture;

/** One outgoing join attempt: WebRTC first, the relay stream as fallback. */
interface JoinConnection extends AutoCloseable {
    /** Completes with the loopback port once the game stream is attached. */
    CompletableFuture<Integer> ready();

    void handleSignal(NostrProtocol.Message message);

    boolean isClosed();

    @Override
    void close();
}
