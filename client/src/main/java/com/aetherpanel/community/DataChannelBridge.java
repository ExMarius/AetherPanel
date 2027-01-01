package com.aetherpanel.community;

import dev.kastle.webrtc.RTCDataChannel;
import dev.kastle.webrtc.RTCDataChannelBuffer;
import dev.kastle.webrtc.RTCDataChannelObserver;
import dev.kastle.webrtc.RTCDataChannelState;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** Adapts one reliable ordered WebRTC data channel to one blocking TCP socket. */
final class DataChannelBridge implements AutoCloseable {
    private static final Logger LOGGER = LoggerFactory.getLogger(DataChannelBridge.class);
    private static final byte DATA = 0;
    private static final byte EOF = 1;
    private static final byte CLOSE = 2;
    private static final int MAX_QUEUED_MESSAGES = 256;

    private final RTCDataChannel channel;
    private final LinkedBlockingQueue<byte[]> incoming = new LinkedBlockingQueue<>();
    private final Object writeLock = new Object();
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean eofSent = new AtomicBoolean();
    private final AtomicBoolean firstSendLogged = new AtomicBoolean();
    private final AtomicBoolean firstReceiveLogged = new AtomicBoolean();
    private final AtomicLong bytesToHost = new AtomicLong();
    private final AtomicLong bytesFromHost = new AtomicLong();
    private volatile long lastActivityMillis;
    private final CompletableFuture<Void> open = new CompletableFuture<>();
    private final ExecutorService io = Executors.newCachedThreadPool(runnable -> {
        Thread thread = new Thread(runnable, "aether-minecraft-bridge");
        thread.setDaemon(true);
        return thread;
    });
    private volatile boolean inputClosed;
    private volatile boolean attached;
    private byte[] current;
    private int currentOffset;
    private Socket socket;

    DataChannelBridge(RTCDataChannel channel) {
        if (channel == null) {
            throw new IllegalArgumentException("Missing WebRTC data channel");
        }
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
                    close();
                }
            }

            @Override
            public void onMessage(RTCDataChannelBuffer buffer) {
                ByteBuffer data = buffer.data.duplicate();
                byte[] message = new byte[data.remaining()];
                data.get(message);
                accept(message);
            }
        });
        RTCDataChannelState state = channel.getState();
        if (state == RTCDataChannelState.OPEN) {
            open.complete(null);
        } else if (state == RTCDataChannelState.CLOSED || state == RTCDataChannelState.CLOSING) {
            open.completeExceptionally(new IOException("WebRTC data channel is closed"));
        }
    }

    /** Total game payload bytes seen in both directions. */
    long totalBytes() {
        return bytesToHost.get() + bytesFromHost.get();
    }

    /** Wall-clock time of the last game bytes in either direction, or 0 if none yet. */
    long lastActivityMillis() {
        return lastActivityMillis;
    }

    CompletableFuture<Void> open() {
        return open;
    }

    /** Starts both directions after the remote data channel is open. */
    void attach(Socket connectedSocket) throws IOException {
        if (connectedSocket == null) {
            throw new NullPointerException("connectedSocket");
        }
        synchronized (this) {
            if (attached) {
                throw new IOException("This WebRTC channel already has a TCP connection");
            }
            if (closed.get()) {
                throw new IOException("The WebRTC channel is closed");
            }
            attached = true;
            socket = connectedSocket;
        }
        try {
            io.execute(() -> socketToChannel(connectedSocket));
            io.execute(() -> channelToSocket(connectedSocket));
        } catch (RuntimeException e) {
            close();
            throw e;
        }
    }

    private void socketToChannel(Socket connectedSocket) {
        try {
            InputStream input = connectedSocket.getInputStream();
            OutputStream output = new ChannelOutputStream();
            // Cap each data-channel message at 1000 bytes: larger messages
            // fragment in SCTP, and on paths with a smaller effective MTU
            // (PPPoE, tunnels, TURN overhead) a lost fragment stalls the
            // whole ordered stream mid-login — small packets pass, the
            // first big burst never arrives. Mirrors the host bridge cap.
            byte[] buffer = new byte[1000];
            int count;
            while (!closed.get() && (count = input.read(buffer)) >= 0) {
                if (count > 0) {
                    output.write(buffer, 0, count);
                    if (firstSendLogged.compareAndSet(false, true)) {
                        LOGGER.info("Sending game bytes to the host (first chunk: " + count + " bytes)");
                    }
                    bytesToHost.addAndGet(count);
                    lastActivityMillis = System.currentTimeMillis();
                }
            }
            output.close();
        } catch (IOException | RuntimeException e) {
            if (!closed.get()) {
                close();
            }
        }
    }

    private void channelToSocket(Socket connectedSocket) {
        try {
            InputStream input = new ChannelInputStream();
            OutputStream output = connectedSocket.getOutputStream();
            byte[] buffer = new byte[16 * 1024];
            int count;
            while (!closed.get() && (count = input.read(buffer)) >= 0) {
                if (count > 0) {
                    output.write(buffer, 0, count);
                    output.flush();
                }
            }
            connectedSocket.shutdownOutput();
        } catch (IOException | RuntimeException e) {
            if (!closed.get()) {
                close();
            }
        }
    }

    private void accept(byte[] message) {
        if (closed.get() || message.length == 0 || inputClosed) {
            return;
        }
        byte kind = message[0];
        if (kind == CLOSE) {
            close();
            return;
        }
        if (kind == EOF) {
            inputClosed = true;
            incoming.offer(new byte[0]);
            return;
        }
        if (kind != DATA) {
            return;
        }
        if (incoming.size() >= MAX_QUEUED_MESSAGES) {
            close();
            return;
        }
        byte[] payload = Arrays.copyOfRange(message, 1, message.length);
        if (payload.length > 0) {
            if (firstReceiveLogged.compareAndSet(false, true)) {
                LOGGER.info("Received game bytes from the host (first chunk: " + payload.length + " bytes)");
            }
            bytesFromHost.addAndGet(payload.length);
            lastActivityMillis = System.currentTimeMillis();
            incoming.offer(payload);
        }
    }

    private void send(byte kind, byte[] payload, int offset, int length) {
        synchronized (writeLock) {
            if (closed.get()) {
                throw new IllegalStateException("WebRTC channel is closed");
            }
            byte[] frame = new byte[length + 1];
            frame[0] = kind;
            if (length > 0) {
                System.arraycopy(payload, offset, frame, 1, length);
            }
            try {
                channel.send(new RTCDataChannelBuffer(ByteBuffer.wrap(frame), true));
            } catch (Exception e) {
                close();
                throw new IllegalStateException("Cannot send on the WebRTC channel", e);
            }
        }
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        inputClosed = true;
        long sentBytes = bytesToHost.get();
        long receivedBytes = bytesFromHost.get();
        if (sentBytes > 0 || receivedBytes > 0) {
            LOGGER.info("Game bridge closed: sent " + sentBytes + " bytes to the host, received "
                    + receivedBytes + " bytes from the host");
        }
        incoming.offer(new byte[0]);
        open.completeExceptionally(new IOException("WebRTC data channel closed"));
        try {
            channel.unregisterObserver();
        } catch (RuntimeException ignored) {
        }
        try {
            channel.close();
        } catch (RuntimeException ignored) {
        }
        try {
            channel.dispose();
        } catch (RuntimeException ignored) {
        }
        Socket currentSocket;
        synchronized (this) {
            currentSocket = socket;
        }
        if (currentSocket != null) {
            try {
                currentSocket.close();
            } catch (IOException ignored) {
            }
        }
        io.shutdownNow();
    }

    private final class ChannelInputStream extends InputStream {
        @Override
        public int read() throws IOException {
            byte[] one = new byte[1];
            int count = read(one, 0, 1);
            return count < 0 ? -1 : one[0] & 0xff;
        }

        @Override
        public int read(byte[] target, int offset, int length) throws IOException {
            if (target == null) {
                throw new NullPointerException("target");
            }
            if (offset < 0 || length < 0 || offset + length > target.length) {
                throw new IndexOutOfBoundsException();
            }
            if (length == 0) {
                return 0;
            }
            while (true) {
                if (current != null && currentOffset < current.length) {
                    int count = Math.min(length, current.length - currentOffset);
                    System.arraycopy(current, currentOffset, target, offset, count);
                    currentOffset += count;
                    if (currentOffset == current.length) {
                        current = null;
                        currentOffset = 0;
                    }
                    return count;
                }
                current = null;
                if (inputClosed && incoming.isEmpty()) {
                    return -1;
                }
                try {
                    byte[] next = incoming.poll(500, TimeUnit.MILLISECONDS);
                    if (next == null) {
                        if (closed.get()) {
                            return -1;
                        }
                        continue;
                    }
                    if (next.length == 0) {
                        inputClosed = true;
                        return -1;
                    }
                    current = next;
                    currentOffset = 0;
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    throw new IOException("Interrupted while reading WebRTC data", e);
                }
            }
        }

        @Override
        public void close() {
            DataChannelBridge.this.close();
        }
    }

    private final class ChannelOutputStream extends OutputStream {
        @Override
        public void write(int value) {
            write(new byte[]{(byte) value}, 0, 1);
        }

        @Override
        public void write(byte[] data, int offset, int length) {
            if (data == null) {
                throw new NullPointerException("data");
            }
            if (offset < 0 || length < 0 || offset + length > data.length) {
                throw new IndexOutOfBoundsException();
            }
            if (length == 0) {
                return;
            }
            send(DATA, data, offset, length);
        }

        @Override
        public void flush() {
            // Each write is handed to WebRTC immediately.
        }

        @Override
        public void close() {
            if (eofSent.compareAndSet(false, true) && !closed.get()) {
                send(EOF, new byte[0], 0, 0);
            }
        }
    }
}
