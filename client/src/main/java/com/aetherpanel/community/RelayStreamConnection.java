package com.aetherpanel.community;

import java.io.IOException;
import java.io.OutputStream;
import java.net.Socket;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.LinkedList;
import java.util.List;
import java.util.TreeMap;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Fallback join transport: the Minecraft byte stream carried as sequenced,
 * acknowledged frames over the Nostr relays themselves. Used only when no
 * direct WebRTC path exists between the two networks. The host side lives in
 * the panel bridge ({@code run_stream}); both sides speak the same framing:
 * {@code data} frames carry {@code seq} + base64 payload, {@code ack}
 * messages carry the highest contiguous {@code seq} received.
 */
final class RelayStreamConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(RelayStreamConnection.class);
    private static final int CHUNK = 8192;
    private static final int WINDOW = 128;
    private static final int MAX_BUFFERED = 256;
    private static final long RETRANSMIT_MS = 2500;

    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final CommunityServer server;
    private final String session = NostrProtocol.newSession();
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final Consumer<Throwable> errorListener;
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean failed = new AtomicBoolean();
    private volatile LoopbackProxy proxy;
    private volatile Socket socket;
    private volatile OutputStream socketOut;
    private volatile String closeReason = "unspecified";

    // Game -> host direction (this side sends).
    private final Object sendLock = new Object();
    private final LinkedList<Unacked> unacked = new LinkedList<>();
    private long nextSeq;

    // Host -> game direction (this side receives and reorders).
    private final Object recvLock = new Object();
    private final TreeMap<Long, byte[]> reorder = new TreeMap<>();
    private long nextExpected;
    private long lastAck = -1;

    private final ScheduledExecutorService retransmitter = Executors.newSingleThreadScheduledExecutor(runnable -> {
        Thread thread = new Thread(runnable, "aether-stream-retransmit");
        thread.setDaemon(true);
        return thread;
    });

    private static final class Unacked {
        final long seq;
        final byte[] bytes;
        long sentMillis;

        Unacked(long seq, byte[] bytes, long sentMillis) {
            this.seq = seq;
            this.bytes = bytes;
            this.sentMillis = sentMillis;
        }
    }

    RelayStreamConnection(NostrProtocol.Identity identity, NostrRelay relay,
                          CommunityServer server, Consumer<Throwable> errorListener) {
        this.identity = identity;
        this.relay = relay;
        this.server = server;
        this.errorListener = errorListener;
        // Ask the host for a stream only after a relay confirmed the subscription
        // to our own topic, so the acceptance cannot be sent while nobody listens.
        relay.selfSubscribed().whenComplete((ignored, error) -> {
            if (closed.get()) {
                return;
            }
            try {
                send(NostrProtocol.Message.control("stream_open", identity.publicKey(),
                        server.hostKey(), session).withServer(server.id()));
            } catch (RuntimeException e) {
                fail(e);
            }
        });
        retransmitter.scheduleWithFixedDelay(this::retransmit, 1, 1, TimeUnit.SECONDS);
    }

    @Override
    public CompletableFuture<Integer> ready() {
        return ready;
    }

    String session() {
        return session;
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
        switch (message.type()) {
            case "stream_ok" -> openLoopback();
            case "data" -> onData(message);
            case "ack" -> onAck(message);
            case "bye" -> {
                closeReason = CommunityClientConnection.describeHostReason(message.reason());
                close();
            }
            default -> {
                // Ignore unrelated messages.
            }
        }
    }

    private void openLoopback() {
        if (closed.get() || proxy != null) {
            return;
        }
        try {
            LoopbackProxy created = new LoopbackProxy(this::attach);
            proxy = created;
            if (!ready.complete(created.port())) {
                created.close();
            }
        } catch (IOException | RuntimeException e) {
            fail(e);
        }
    }

    private void attach(Socket accepted) {
        socket = accepted;
        try {
            synchronized (recvLock) {
                socketOut = accepted.getOutputStream();
                drainLocked();
            }
        } catch (IOException e) {
            fail(e);
            return;
        } catch (RuntimeException e) {
            fail(e);
            return;
        }
        Thread reader = new Thread(this::readLoop, "aether-stream-reader");
        reader.setDaemon(true);
        reader.start();
    }

    /** Reads the game socket and publishes each chunk as one sequenced frame. */
    private void readLoop() {
        Socket current = socket;
        byte[] buffer = new byte[CHUNK];
        try {
            var input = current.getInputStream();
            int count;
            while (!closed.get() && (count = input.read(buffer)) >= 0) {
                if (count == 0) {
                    continue;
                }
                byte[] frame = Arrays.copyOf(buffer, count);
                long seq;
                synchronized (sendLock) {
                    while (unacked.size() >= WINDOW && !closed.get()) {
                        try {
                            sendLock.wait(500);
                        } catch (InterruptedException e) {
                            Thread.currentThread().interrupt();
                            return;
                        }
                    }
                    if (closed.get()) {
                        return;
                    }
                    seq = nextSeq++;
                    unacked.addLast(new Unacked(seq, frame, System.currentTimeMillis()));
                }
                publishData(seq, frame);
            }
        } catch (IOException ignored) {
            // The game client went away, or we closed the socket ourselves.
        } finally {
            if (!closed.get()) {
                close();
            }
        }
    }

    private void onData(NostrProtocol.Message message) {
        if (message.seq() == null || message.b64() == null) {
            return;
        }
        byte[] bytes;
        try {
            bytes = Base64.getDecoder().decode(message.b64());
        } catch (IllegalArgumentException e) {
            return;
        }
        if (bytes.length > CHUNK * 2) {
            return;
        }
        long ackToSend = -1;
        boolean writeFailed = false;
        synchronized (recvLock) {
            long seq = message.seq();
            if (seq >= nextExpected
                    && !(seq > nextExpected && reorder.size() >= MAX_BUFFERED)) {
                reorder.putIfAbsent(seq, bytes);
            }
            try {
                drainLocked();
            } catch (IOException e) {
                writeFailed = true;
            }
            if (nextExpected > 0 && nextExpected - 1 != lastAck) {
                ackToSend = nextExpected - 1;
                lastAck = ackToSend;
            }
        }
        if (writeFailed) {
            fail(new IOException("Could not write to the game connection"));
            return;
        }
        if (ackToSend >= 0) {
            send(NostrProtocol.Message.streamAck(identity.publicKey(), server.hostKey(),
                    session, ackToSend));
        }
    }

    /** Caller holds {@code recvLock}. Writes every contiguous frame to the game. */
    private void drainLocked() throws IOException {
        OutputStream out = socketOut;
        if (out == null) {
            return;
        }
        byte[] bytes;
        while ((bytes = reorder.remove(nextExpected)) != null) {
            out.write(bytes);
            out.flush();
            nextExpected++;
        }
    }

    private void onAck(NostrProtocol.Message message) {
        if (message.seq() == null) {
            return;
        }
        synchronized (sendLock) {
            while (!unacked.isEmpty() && unacked.peekFirst().seq <= message.seq()) {
                unacked.pollFirst();
            }
            sendLock.notifyAll();
        }
    }

    private void retransmit() {
        if (closed.get()) {
            return;
        }
        long now = System.currentTimeMillis();
        List<Unacked> due = new ArrayList<>();
        synchronized (sendLock) {
            for (Unacked frame : unacked) {
                if (now - frame.sentMillis >= RETRANSMIT_MS) {
                    frame.sentMillis = now;
                    due.add(frame);
                }
            }
        }
        for (Unacked frame : due) {
            publishData(frame.seq, frame.bytes);
        }
    }

    private void publishData(long seq, byte[] bytes) {
        if (closed.get()) {
            return;
        }
        try {
            send(NostrProtocol.Message.streamData(identity.publicKey(), server.hostKey(),
                    session, seq, Base64.getEncoder().encodeToString(bytes)));
        } catch (RuntimeException e) {
            LOGGER.warn("Could not publish stream frame " + seq, e);
        }
    }

    private void send(NostrProtocol.Message message) {
        if (closed.get()) {
            return;
        }
        NostrProtocol.Event event = NostrProtocol.signDirect(identity,
                NostrProtocol.selfTopic(server.hostKey()), server.hostKey(), message.toJsonString());
        relay.publish(event);
    }

    private void fail(Throwable error) {
        if (!failed.compareAndSet(false, true)) {
            return;
        }
        closeReason = error == null ? "unknown error" : error.toString();
        LOGGER.warn("Relay-stream connection failed for session " + session, error);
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
        LOGGER.info("Closing relay-stream connection for session {}; reason={}", session, closeReason);
        retransmitter.shutdownNow();
        LoopbackProxy currentProxy = proxy;
        if (currentProxy != null) {
            currentProxy.close();
        }
        Socket currentSocket = socket;
        if (currentSocket != null) {
            try {
                currentSocket.close();
            } catch (IOException ignored) {
            }
        }
        ready.completeExceptionally(new IOException("Relay-stream connection closed (" + closeReason + ")"));
    }
}
