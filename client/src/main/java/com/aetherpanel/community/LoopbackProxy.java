package com.aetherpanel.community;

import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/** A loopback-only, single-connection TCP listener for Minecraft's normal client stack. */
final class LoopbackProxy implements AutoCloseable {
    private final ServerSocket server;
    private final int port;
    private final Consumer<Socket> consumer;
    private final Set<Socket> sockets = ConcurrentHashMap.newKeySet();
    private final AtomicBoolean accepted = new AtomicBoolean();
    private final Thread acceptThread;
    private volatile boolean closed;

    LoopbackProxy(Consumer<Socket> consumer) throws IOException {
        this.consumer = consumer;
        this.server = new ServerSocket();
        this.server.bind(new InetSocketAddress("127.0.0.1", 0), 1);
        this.port = server.getLocalPort();
        this.acceptThread = new Thread(this::acceptLoop, "aether-loopback-proxy");
        this.acceptThread.setDaemon(true);
        this.acceptThread.start();
    }

    int port() {
        return port;
    }

    private void acceptLoop() {
        try {
            Socket socket = server.accept();
            if (closed || !accepted.compareAndSet(false, true)) {
                closeSocket(socket);
                return;
            }
            sockets.add(socket);
            try {
                // No Nagle on the game socket: on Windows loopback, Nagle plus
                // delayed ACK stalls small Minecraft packets for up to ~200 ms,
                // which feels exactly like server lag on an otherwise healthy
                // connection.
                socket.setTcpNoDelay(true);
            } catch (IOException ignored) {
            }
            // One data channel carries one TCP stream. Do not leave a second
            // loopback listener that could not be attached to this channel.
            try {
                server.close();
            } catch (IOException ignored) {
            }
            try {
                consumer.accept(socket);
            } catch (RuntimeException e) {
                closeSocket(socket);
                throw e;
            }
        } catch (IOException e) {
            if (!closed) {
                // The connection owner reports a failed/closed channel through
                // its own error path; an accept failure must not kill the game.
                return;
            }
        }
    }

    private void closeSocket(Socket socket) {
        sockets.remove(socket);
        try {
            socket.close();
        } catch (IOException ignored) {
        }
    }

    @Override
    public void close() {
        if (closed) {
            return;
        }
        closed = true;
        try {
            server.close();
        } catch (IOException ignored) {
        }
        for (Socket socket : sockets) {
            closeSocket(socket);
        }
        sockets.clear();
    }
}
