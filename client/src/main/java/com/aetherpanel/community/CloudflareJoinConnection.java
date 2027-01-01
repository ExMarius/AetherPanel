package com.aetherpanel.community;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.Socket;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.WebSocket;
import java.nio.ByteBuffer;
import java.time.Duration;
import java.util.ArrayDeque;
import java.util.Arrays;
import java.util.Deque;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionStage;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Join leg over a Cloudflare quick tunnel. The host panel spawns
 * {@code cloudflared tunnel --url} against a tiny local WebSocket bridge
 * and offers the resulting {@code trycloudflare.com} URL inside the
 * encrypted signaling channel. Dialing it is an ordinary outbound
 * WebSocket connection from this mod (JDK {@link WebSocket}) — guests
 * install nothing, and the tunnel works behind any NAT on the host side
 * because cloudflared itself only ever dials out to Cloudflare's edge.
 *
 * The tunnel URL is printed by cloudflared as soon as the edge
 * connection registers, but the first connection attempt can still race
 * edge propagation, so the leg retries a few times before giving up
 * (the other racing legs keep the join alive meanwhile).
 */
final class CloudflareJoinConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(CloudflareJoinConnection.class);
    private static final int DEFAULT_MAX_ATTEMPTS = 8;
    private static final long DEFAULT_RETRY_DELAY_MS = 1_500;

    private final String url;
    private final int maxAttempts;
    private final long retryDelayMs;
    private final HttpClient client = HttpClient.newBuilder()
            .connectTimeout(Duration.ofSeconds(10))
            .build();
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final AtomicBoolean closed = new AtomicBoolean();
    private volatile LoopbackProxy proxy;
    private volatile WebSocket socket;
    private volatile Socket gameSocket;
    /** Guards {@link #gameOut} and {@link #pending} (listener + pump threads). */
    private final Object streamLock = new Object();
    private OutputStream gameOut;
    private final Deque<byte[]> pending = new ArrayDeque<>();

    CloudflareJoinConnection(String url) {
        this(url, DEFAULT_MAX_ATTEMPTS, DEFAULT_RETRY_DELAY_MS);
    }

    CloudflareJoinConnection(String url, int maxAttempts, long retryDelayMs) {
        this.url = toWebSocketUrl(url);
        this.maxAttempts = Math.max(1, maxAttempts);
        this.retryDelayMs = Math.max(0, retryDelayMs);
        Thread thread = new Thread(this::connect, "aether-cf-join");
        thread.setDaemon(true);
        thread.start();
    }

    private void connect() {
        Throwable lastError = null;
        for (int attempt = 1; attempt <= maxAttempts && !closed.get(); attempt++) {
            Listener listener = new Listener();
            try {
                WebSocket opened = client.newWebSocketBuilder()
                        .connectTimeout(Duration.ofSeconds(8))
                        .buildAsync(URI.create(url), listener)
                        .get(12, TimeUnit.SECONDS);
                socket = opened;
                boolean open = listener.opened.await(12, TimeUnit.SECONDS);
                if (open && !listener.failed && !closed.get()) {
                    LoopbackProxy createdProxy = new LoopbackProxy(this::bridge);
                    proxy = createdProxy;
                    if (closed.get()) {
                        createdProxy.close();
                        opened.sendClose(WebSocket.NORMAL_CLOSURE, "AetherPanel closed");
                        return;
                    }
                    if (ready.complete(createdProxy.port())) {
                        LOGGER.info("Cloudflare leg connected via {}", url);
                    } else {
                        createdProxy.close();
                        opened.sendClose(WebSocket.NORMAL_CLOSURE, "AetherPanel closed");
                    }
                    return;
                }
                lastError = new IOException("websocket closed during handshake");
                WebSocket current = socket;
                if (current != null) {
                    current.sendClose(WebSocket.NORMAL_CLOSURE, "AetherPanel closed");
                    socket = null;
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                break;
            } catch (Exception e) {
                lastError = e;
            }
            if (!closed.get() && attempt < maxAttempts) {
                try {
                    Thread.sleep(retryDelayMs);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    break;
                }
            }
        }
        if (!closed.get()) {
            LOGGER.info("Cloudflare leg to {} failed ({}); other legs continue",
                    url, lastError == null ? "unknown" : lastError.getMessage());
            ready.completeExceptionally(lastError instanceof IOException
                    ? (IOException) lastError
                    : new IOException("Cloudflare leg failed: " + lastError));
        }
    }

    private void bridge(Socket game) {
        gameSocket = game;
        synchronized (streamLock) {
            try {
                gameOut = game.getOutputStream();
                byte[] queued;
                while ((queued = pending.pollFirst()) != null) {
                    gameOut.write(queued);
                }
                gameOut.flush();
            } catch (IOException e) {
                teardown();
                return;
            }
        }
        Thread pump = new Thread(() -> pumpGameToSocket(game), "aether-cf-upstream");
        pump.setDaemon(true);
        pump.start();
    }

    private void pumpGameToSocket(Socket game) {
        try {
            InputStream in = game.getInputStream();
            byte[] buffer = new byte[16 * 1024];
            int read;
            while ((read = in.read(buffer)) >= 0) {
                if (read == 0) {
                    continue;
                }
                WebSocket current = socket;
                if (current == null) {
                    break;
                }
                // Block until this frame is sent: natural flow control, and
                // the JDK WebSocket requires sends to be strictly ordered.
                current.sendBinary(ByteBuffer.wrap(Arrays.copyOf(buffer, read)), true)
                        .get(15, TimeUnit.SECONDS);
            }
        } catch (Exception ignored) {
            // Either side ended the session; teardown below is the cleanup.
        }
        teardown();
    }

    private void writeToGame(byte[] bytes) {
        boolean failed = false;
        synchronized (streamLock) {
            if (gameOut == null) {
                pending.addLast(bytes);
                return;
            }
            try {
                gameOut.write(bytes);
                gameOut.flush();
            } catch (IOException e) {
                failed = true;
            }
        }
        if (failed) {
            teardown();
        }
    }

    /** The socket died after the join was already won: close everything so
     *  the game client disconnects cleanly instead of hanging. */
    private void teardown() {
        if (ready.isDone() && !ready.isCompletedExceptionally()) {
            close();
        }
    }

    private final class Listener implements WebSocket.Listener {
        private final CountDownLatch opened = new CountDownLatch(1);
        private volatile boolean failed;

        @Override
        public void onOpen(WebSocket webSocket) {
            socket = webSocket;
            webSocket.request(1);
            opened.countDown();
        }

        @Override
        public CompletionStage<?> onBinary(WebSocket webSocket, ByteBuffer data, boolean last) {
            byte[] bytes = new byte[data.remaining()];
            data.get(bytes);
            if (bytes.length > 0) {
                writeToGame(bytes);
            }
            if (last) {
                webSocket.request(1);
            }
            return null;
        }

        @Override
        public CompletionStage<?> onText(WebSocket webSocket, CharSequence dataText, boolean last) {
            if (last) {
                webSocket.request(1);
            }
            return null;
        }

        @Override
        public void onError(WebSocket webSocket, Throwable error) {
            failed = true;
            opened.countDown();
            teardown();
        }

        @Override
        public CompletionStage<?> onClose(WebSocket webSocket, int statusCode, String reason) {
            failed = true;
            opened.countDown();
            teardown();
            return null;
        }
    }

    @Override
    public CompletableFuture<Integer> ready() {
        return ready;
    }

    @Override
    public void handleSignal(NostrProtocol.Message message) {
        // The tunnel URL was the only signaling this leg needs.
    }

    @Override
    public boolean isClosed() {
        return closed.get();
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        LoopbackProxy currentProxy = proxy;
        if (currentProxy != null) {
            currentProxy.close();
        }
        Socket game = gameSocket;
        if (game != null) {
            closeQuietly(game);
        }
        WebSocket current = socket;
        if (current != null) {
            current.sendClose(WebSocket.NORMAL_CLOSURE, "AetherPanel closed");
        }
        ready.completeExceptionally(new IOException("Cloudflare connection closed"));
    }

    private static String toWebSocketUrl(String value) {
        String trimmed = value == null ? "" : value.trim();
        if (trimmed.startsWith("https://")) {
            return "wss://" + trimmed.substring("https://".length());
        }
        if (trimmed.startsWith("http://")) {
            return "ws://" + trimmed.substring("http://".length());
        }
        if (trimmed.startsWith("wss://") || trimmed.startsWith("ws://")) {
            return trimmed;
        }
        return "wss://" + trimmed;
    }

    private static void closeQuietly(Socket socket) {
        if (socket != null) {
            try {
                socket.close();
            } catch (IOException ignored) {
            }
        }
    }
}
