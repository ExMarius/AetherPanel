package com.aetherpanel.community;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Join leg over a plain TCP socket to the host's router-mapped Minecraft
 * port. The panel asks the home router to open the forward automatically
 * (PCP, then NAT-PMP, then UPnP — the automated equivalent of manual port
 * forwarding) and offers the public endpoint over the encrypted signaling
 * channel. Dialing it is an ordinary outbound TCP connection: it works
 * from behind any guest NAT and feels exactly like a port-forwarded server.
 */
final class DirectTcpJoinConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(DirectTcpJoinConnection.class);
    private static final int CONNECT_TIMEOUT_MS = 4_000;

    private final String host;
    private final int port;
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final AtomicBoolean closed = new AtomicBoolean();
    private volatile Socket upstream;
    private volatile LoopbackProxy proxy;

    DirectTcpJoinConnection(String host, int port) {
        this.host = host;
        this.port = port;
        Thread thread = new Thread(this::connect, "aether-tcp-join");
        thread.setDaemon(true);
        thread.start();
    }

    private void connect() {
        Socket created = null;
        try {
            created = new Socket();
            created.setTcpNoDelay(true);
            created.connect(new InetSocketAddress(host, port), CONNECT_TIMEOUT_MS);
            upstream = created;
            final Socket up = created;
            LoopbackProxy createdProxy = new LoopbackProxy(game -> bridge(game, up));
            proxy = createdProxy;
            if (closed.get()) {
                createdProxy.close();
                closeQuietly(created);
                return;
            }
            if (ready.complete(createdProxy.port())) {
                LOGGER.info("Direct TCP leg connected to {}:{}", host, port);
            } else {
                // Another leg already won the join; this one is redundant.
                createdProxy.close();
                closeQuietly(created);
            }
        } catch (IOException | RuntimeException e) {
            closeQuietly(created);
            if (!closed.get()) {
                LOGGER.info("Direct TCP leg to {}:{} failed ({}); other legs continue",
                        host, port, e.getMessage());
            }
            ready.completeExceptionally(e);
        }
    }

    private void bridge(Socket game, Socket up) {
        Thread upThread = new Thread(() -> pump(up, game), "aether-tcp-upstream");
        upThread.setDaemon(true);
        upThread.start();
        pump(game, up);
        closeQuietly(game);
        closeQuietly(up);
    }

    private void pump(Socket from, Socket to) {
        try {
            InputStream in = from.getInputStream();
            OutputStream out = to.getOutputStream();
            byte[] buffer = new byte[16 * 1024];
            int read;
            while ((read = in.read(buffer)) >= 0) {
                if (read == 0) {
                    continue;
                }
                out.write(buffer, 0, read);
                out.flush();
            }
        } catch (IOException ignored) {
            // Either side ended the session; closing both is the teardown.
        } finally {
            closeQuietly(from);
            closeQuietly(to);
        }
    }

    @Override
    public CompletableFuture<Integer> ready() {
        return ready;
    }

    @Override
    public void handleSignal(NostrProtocol.Message message) {
        // The endpoint was the only signaling this leg needs.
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
        closeQuietly(upstream);
        ready.completeExceptionally(new IOException("Direct TCP connection closed"));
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
