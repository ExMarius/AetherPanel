package com.aetherpanel.community;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.UnknownHostException;
import java.util.ArrayList;
import java.util.Hashtable;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;
import javax.naming.directory.Attribute;
import javax.naming.directory.Attributes;
import javax.naming.directory.InitialDirContext;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Loopback entry point for the e4mc relay leg. The game client connects here
 * exactly as it would to any other loopback endpoint; the first packet it
 * sends is its Minecraft handshake, whose server-address field names this
 * loopback listener. The public e4mc relay routes guest connections by that
 * field, so this proxy rewrites it to the relay domain the host handed us,
 * then pipes the connection to the relay's TCP port byte for byte.
 */
final class E4mcProxy implements AutoCloseable {
    private static final Logger LOGGER = LoggerFactory.getLogger(E4mcProxy.class);
    /** Public guest port of the e4mc relays (the mod's domains resolve here). */
    static final int RELAY_PORT = 25575;
    private static final int MAX_HANDSHAKE_BYTES = 8192;
    private static final int RELAY_CONNECT_TIMEOUT_MS = 4_000;

    private final ServerSocket server;
    private final int port;
    private final String domain;
    private final AtomicBoolean accepted = new AtomicBoolean();
    private final Thread acceptThread;
    private volatile boolean closed;
    private volatile Socket game;
    private volatile Socket relay;

    E4mcProxy(String domain) throws IOException {
        this.domain = domain;
        this.server = new ServerSocket();
        this.server.bind(new InetSocketAddress("127.0.0.1", 0), 1);
        this.port = server.getLocalPort();
        this.acceptThread = new Thread(this::acceptLoop, "aether-e4mc-proxy");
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
                closeQuietly(socket);
                return;
            }
            game = socket;
            try {
                server.close();
            } catch (IOException ignored) {
            }
            serve(socket);
        } catch (IOException e) {
            if (!closed) {
                LOGGER.debug("e4mc proxy listener ended: {}", e.getMessage());
            }
        }
    }

    private void serve(Socket gameSocket) {
        Socket relaySocket = null;
        try {
            gameSocket.setTcpNoDelay(true);
            InputStream in = gameSocket.getInputStream();
            byte[] framed = readFirstPacket(in);
            if (framed == null) {
                return;
            }
            relaySocket = connectRelay(domain);
            relay = relaySocket;
            OutputStream relayOut = relaySocket.getOutputStream();
            relayOut.write(framed);
            relayOut.flush();
            final Socket relayFinal = relaySocket;
            Thread up = new Thread(() -> copy(in, relayFinal), "aether-e4mc-up");
            up.setDaemon(true);
            up.start();
            copy(relaySocket.getInputStream(), gameSocket);
        } catch (IOException e) {
            LOGGER.debug("e4mc relay connection ended: {}", e.getMessage());
        } finally {
            closeQuietly(gameSocket);
            closeQuietly(relaySocket);
        }
    }

    /**
     * Connects to the relay's guest port the way the vanilla client would:
     * SRV first ({@code _minecraft._tcp.<domain>}), then every resolved
     * address of the domain itself, IPv4 before IPv6. Trying a single
     * resolved address is not enough: a name that picks an unreachable IPv6
     * (or a relay whose guest port comes from SRV) times out forever, while
     * the next address would have answered immediately.
     */
    static Socket connectRelay(String domain) throws IOException {
        List<InetSocketAddress> candidates = relayCandidates(domain);
        if (candidates.isEmpty()) {
            throw new UnknownHostException(domain);
        }
        // Race every candidate at once instead of probing sequentially: a
        // dead address (an unreachable IPv6 is common) used to burn a full
        // connect timeout before the next candidate was even tried. The
        // first socket that connects wins; latecomers close themselves.
        int racersCount = Math.min(candidates.size(), 8);
        java.util.concurrent.BlockingQueue<Socket> successes = new java.util.concurrent.LinkedBlockingQueue<>();
        java.util.concurrent.atomic.AtomicInteger pending = new java.util.concurrent.atomic.AtomicInteger(racersCount);
        java.util.concurrent.atomic.AtomicReference<IOException> last = new java.util.concurrent.atomic.AtomicReference<>();
        java.util.concurrent.atomic.AtomicBoolean finished = new java.util.concurrent.atomic.AtomicBoolean();
        for (int i = 0; i < racersCount; i++) {
            InetSocketAddress candidate = candidates.get(i);
            Thread racer = new Thread(() -> {
                Socket socket = new Socket();
                try {
                    socket.connect(candidate, RELAY_CONNECT_TIMEOUT_MS);
                    socket.setTcpNoDelay(true);
                    if (finished.get()) {
                        closeQuietly(socket);
                    } else {
                        successes.offer(socket);
                        if (finished.get() && successes.remove(socket)) {
                            // Lost the race while offering; take it back.
                            closeQuietly(socket);
                        }
                    }
                } catch (IOException e) {
                    last.compareAndSet(null, e);
                    closeQuietly(socket);
                } finally {
                    pending.decrementAndGet();
                }
            }, "aether-e4mc-race");
            racer.setDaemon(true);
            racer.start();
        }
        try {
            while (true) {
                Socket winner = successes.poll(50, java.util.concurrent.TimeUnit.MILLISECONDS);
                if (winner != null) {
                    finished.set(true);
                    Socket extra;
                    while ((extra = successes.poll()) != null) {
                        closeQuietly(extra);
                    }
                    return winner;
                }
                if (pending.get() == 0) {
                    break;
                }
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            finished.set(true);
            Socket extra;
            while ((extra = successes.poll()) != null) {
                closeQuietly(extra);
            }
            throw new IOException("Interrupted while connecting to the e4mc relay", e);
        }
        finished.set(true);
        IOException error = last.get();
        throw error != null ? error : new UnknownHostException(domain);
    }

    private static List<InetSocketAddress> relayCandidates(String domain) {
        List<InetSocketAddress> candidates = new ArrayList<>();
        candidates.addAll(srvCandidates(domain));
        try {
            for (InetAddress address : InetAddress.getAllByName(domain)) {
                candidates.add(new InetSocketAddress(address, RELAY_PORT));
            }
        } catch (RuntimeException | UnknownHostException ignored) {
            // SRV candidates (if any) still stand; the caller reports the failure.
        }
        // IPv4 first: broken-IPv6 networks are common, and a 25575 listener
        // on the relay is reachable over v4 in every known deployment.
        candidates.sort((a, b) -> Boolean.compare(a.getAddress() instanceof java.net.Inet6Address,
                b.getAddress() instanceof java.net.Inet6Address));
        return candidates;
    }

    /** SRV answers for {@code _minecraft._tcp.<domain>}, in resolver order. */
    private static List<InetSocketAddress> srvCandidates(String domain) {
        List<InetSocketAddress> out = new ArrayList<>();
        try {
            Hashtable<String, String> env = new Hashtable<>();
            env.put("java.naming.factory.initial", "com.sun.jndi.dns.DnsContextFactory");
            InitialDirContext context = new InitialDirContext(env);
            Attributes attributes = context.getAttributes("dns:/_minecraft._tcp." + domain,
                    new String[]{"SRV"});
            Attribute srv = attributes.get("SRV");
            if (srv == null) {
                return out;
            }
            for (int i = 0; i < srv.size(); i++) {
                // SRV record: priority weight port target.
                String[] parts = String.valueOf(srv.get(i)).trim().split("\\s+");
                if (parts.length != 4) {
                    continue;
                }
                int port = Integer.parseInt(parts[2]);
                String target = parts[3].endsWith(".")
                        ? parts[3].substring(0, parts[3].length() - 1) : parts[3];
                if (port < 1 || port > 65535 || target.isEmpty() || target.equals(".")) {
                    continue;
                }
                for (InetAddress address : InetAddress.getAllByName(target)) {
                    out.add(new InetSocketAddress(address, port));
                }
            }
        } catch (Exception ignored) {
            // No SRV (or no JNDI DNS here): the direct candidates apply.
        }
        return out;
    }

    /** Reads one framed packet (or a legacy ping byte) and rewrites its handshake. */
    private byte[] readFirstPacket(InputStream in) throws IOException {
        int first = in.read();
        if (first < 0) {
            return null;
        }
        if (first == 0xFE) {
            // Legacy server-list ping: the relay answers it itself.
            return new byte[]{(byte) 0xFE};
        }
        int length = first & 0x7F;
        int shift = 7;
        int b = first;
        // The first byte is already consumed; continue the length VarInt.
        while ((b & 0x80) != 0) {
            b = in.read();
            if (b < 0 || shift > 28) {
                return null;
            }
            length |= (b & 0x7F) << shift;
            shift += 7;
        }
        if (length <= 0 || length > MAX_HANDSHAKE_BYTES) {
            return null;
        }
        byte[] payload = in.readNBytes(length);
        if (payload.length != length) {
            return null;
        }
        byte[] rewritten = rewriteHandshake(payload, domain);
        return rewritten != null ? rewritten : frame(payload);
    }

    private void copy(InputStream in, Socket target) {
        try {
            OutputStream out = target.getOutputStream();
            byte[] buffer = new byte[16 * 1024];
            int n;
            while ((n = in.read(buffer)) >= 0) {
                if (n == 0) {
                    continue;
                }
                out.write(buffer, 0, n);
                out.flush();
            }
        } catch (IOException ignored) {
            // One side hung up; the finally block in serve() closes both.
        } finally {
            closeQuietly(target);
        }
    }

    /**
     * Rebuilds a handshake packet payload (packet id 0) with {@code domain} as
     * the server address, keeping the protocol version, port and next-state
     * fields untouched. Returns {@code null} when the payload is not a
     * handshake, so the caller can forward it as-is.
     */
    static byte[] rewriteHandshake(byte[] payload, String domain) {
        try {
            Cursor cursor = new Cursor(payload);
            if (cursor.varInt() != 0) {
                return null;
            }
            int protocolStart = cursor.pos;
            cursor.varInt();
            byte[] protocol = cursor.slice(protocolStart, cursor.pos);
            int addressLength = cursor.varInt();
            if (addressLength < 0 || cursor.pos + addressLength > payload.length) {
                return null;
            }
            cursor.pos += addressLength;
            if (cursor.pos + 2 > payload.length) {
                return null;
            }
            byte[] port = cursor.slice(cursor.pos, cursor.pos + 2);
            cursor.pos += 2;
            int nextStart = cursor.pos;
            cursor.varInt();
            byte[] nextState = cursor.slice(nextStart, cursor.pos);
            byte[] trailing = cursor.slice(cursor.pos, payload.length);

            byte[] domainBytes = domain.getBytes(java.nio.charset.StandardCharsets.UTF_8);
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            writeVarInt(out, 0);
            out.write(protocol, 0, protocol.length);
            writeVarInt(out, domainBytes.length);
            out.write(domainBytes, 0, domainBytes.length);
            out.write(port, 0, port.length);
            out.write(nextState, 0, nextState.length);
            out.write(trailing, 0, trailing.length);
            return frame(out.toByteArray());
        } catch (RuntimeException e) {
            return null;
        }
    }

    /** Frames a payload with its VarInt length prefix, as on the wire. */
    static byte[] frame(byte[] payload) {
        ByteArrayOutputStream out = new ByteArrayOutputStream(payload.length + 2);
        writeVarInt(out, payload.length);
        out.write(payload, 0, payload.length);
        return out.toByteArray();
    }

    static void writeVarInt(ByteArrayOutputStream out, int value) {
        while ((value & ~0x7F) != 0) {
            out.write((value & 0x7F) | 0x80);
            value >>>= 7;
        }
        out.write(value);
    }

    private static void closeQuietly(Socket socket) {
        if (socket != null) {
            try {
                socket.close();
            } catch (IOException ignored) {
            }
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
        closeQuietly(game);
        closeQuietly(relay);
    }

    /** Minimal cursor over a handshake payload. */
    private static final class Cursor {
        private final byte[] bytes;
        private int pos;

        Cursor(byte[] bytes) {
            this.bytes = bytes;
        }

        int varInt() {
            int value = 0;
            for (int shift = 0; shift < 35; shift += 7) {
                if (pos >= bytes.length) {
                    throw new IllegalArgumentException("truncated varint");
                }
                int b = bytes[pos++] & 0xFF;
                value |= (b & 0x7F) << shift;
                if ((b & 0x80) == 0) {
                    return value;
                }
            }
            throw new IllegalArgumentException("varint too long");
        }

        byte[] slice(int from, int to) {
            byte[] result = new byte[to - from];
            System.arraycopy(bytes, from, result, 0, result.length);
            return result;
        }
    }
}
