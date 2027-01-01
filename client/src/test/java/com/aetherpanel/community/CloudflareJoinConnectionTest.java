package com.aetherpanel.community;

import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Base64;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * Exercises the Cloudflare quick-tunnel join leg against a minimal raw
 * WebSocket echo server (handshake + masked-frame decoding written here
 * so the test needs no extra test dependency). The real Cloudflare edge
 * is just an HTTP/WebSocket proxy in front of the panel's bridge; what
 * matters locally is that game bytes survive the leg intact.
 */
class CloudflareJoinConnectionTest {

    @Test
    void gameBytesFlowThroughWebSocketEcho() throws Exception {
        try (EchoWebSocketServer server = new EchoWebSocketServer()) {
            CloudflareJoinConnection leg = new CloudflareJoinConnection(
                    "http://127.0.0.1:" + server.port(), 3, 100);
            try {
                int loopbackPort = leg.ready().get(15, TimeUnit.SECONDS);
                try (Socket game = new Socket()) {
                    game.connect(new InetSocketAddress("127.0.0.1", loopbackPort), 5_000);
                    game.setSoTimeout(10_000);
                    game.getOutputStream().write("hello cloudflare".getBytes(StandardCharsets.UTF_8));
                    game.getOutputStream().flush();
                    byte[] echoed = new byte["hello cloudflare".length()];
                    readFully(game.getInputStream(), echoed);
                    assertEquals("hello cloudflare", new String(echoed, StandardCharsets.UTF_8));

                    game.getOutputStream().write("second frame".getBytes(StandardCharsets.UTF_8));
                    game.getOutputStream().flush();
                    byte[] echoedAgain = new byte["second frame".length()];
                    readFully(game.getInputStream(), echoedAgain);
                    assertEquals("second frame", new String(echoedAgain, StandardCharsets.UTF_8));
                }
            } finally {
                leg.close();
            }
        }
    }

    @Test
    void unreachableTunnelFailsAfterRetries() {
        CloudflareJoinConnection leg = new CloudflareJoinConnection("ws://127.0.0.1:1", 2, 100);
        try {
            ExecutionException failure = assertThrows(ExecutionException.class,
                    () -> leg.ready().get(20, TimeUnit.SECONDS));
            assertTrue(failure.getCause() instanceof IOException,
                    "expected an IOException cause, got " + failure.getCause());
        } finally {
            leg.close();
        }
    }

    private static void readFully(InputStream in, byte[] target) throws IOException {
        int offset = 0;
        while (offset < target.length) {
            int read = in.read(target, offset, target.length - offset);
            if (read < 0) {
                throw new EOFException("stream ended after " + offset + " bytes");
            }
            offset += read;
        }
    }

    /** Minimal WebSocket echo server: 101 handshake, then binary echo. */
    private static final class EchoWebSocketServer implements AutoCloseable {
        private final ServerSocket server;
        private volatile Socket clientSocket;
        private final Thread thread;

        EchoWebSocketServer() throws IOException {
            server = new ServerSocket();
            server.bind(new InetSocketAddress("127.0.0.1", 0));
            thread = new Thread(this::serve, "test-ws-echo");
            thread.setDaemon(true);
            thread.start();
        }

        int port() {
            return server.getLocalPort();
        }

        private void serve() {
            try (Socket socket = server.accept()) {
                clientSocket = socket;
                InputStream in = socket.getInputStream();
                OutputStream out = socket.getOutputStream();
                String key = readHandshake(in);
                String accept = Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-1")
                        .digest((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
                                .getBytes(StandardCharsets.US_ASCII)));
                out.write(("HTTP/1.1 101 Switching Protocols\r\n"
                        + "Upgrade: websocket\r\n"
                        + "Connection: Upgrade\r\n"
                        + "Sec-WebSocket-Accept: " + accept + "\r\n\r\n").getBytes(StandardCharsets.US_ASCII));
                out.flush();
                echoLoop(in, out);
            } catch (Exception ignored) {
                // Test teardown closes the sockets; failures surface via timeouts.
            }
        }

        private String readHandshake(InputStream in) throws IOException {
            ByteArrayOutputStream headers = new ByteArrayOutputStream();
            int[] tail = {-1, -1, -1};
            int next;
            while ((next = in.read()) != -1) {
                headers.write(next);
                if (tail[0] == '\r' && tail[1] == '\n' && tail[2] == '\r' && next == '\n') {
                    break;
                }
                tail[0] = tail[1];
                tail[1] = tail[2];
                tail[2] = next;
            }
            for (String line : headers.toString(StandardCharsets.US_ASCII).split("\r\n")) {
                if (line.toLowerCase().startsWith("sec-websocket-key:")) {
                    return line.substring(line.indexOf(':') + 1).trim();
                }
            }
            throw new IOException("missing Sec-WebSocket-Key");
        }

        private void echoLoop(InputStream in, OutputStream out) throws IOException {
            byte[] header = new byte[2];
            while (true) {
                readFully(in, header);
                int opcode = header[0] & 0x0F;
                boolean masked = (header[1] & 0x80) != 0;
                long length = header[1] & 0x7F;
                if (length == 126) {
                    byte[] ext = new byte[2];
                    readFully(in, ext);
                    length = ((ext[0] & 0xFF) << 8) | (ext[1] & 0xFF);
                } else if (length == 127) {
                    byte[] ext = new byte[8];
                    readFully(in, ext);
                    length = 0;
                    for (byte b : ext) {
                        length = (length << 8) | (b & 0xFF);
                    }
                }
                byte[] mask = new byte[4];
                if (masked) {
                    readFully(in, mask);
                }
                byte[] payload = new byte[(int) length];
                readFully(in, payload);
                if (masked) {
                    for (int i = 0; i < payload.length; i++) {
                        payload[i] ^= mask[i % 4];
                    }
                }
                switch (opcode) {
                    case 8 -> {
                        writeFrame(out, 0x8, new byte[0]);
                        return;
                    }
                    case 9 -> writeFrame(out, 0xA, payload);
                    case 1, 2 -> writeFrame(out, 0x2, payload);
                    default -> {
                        // Continuation/pong frames: nothing to echo.
                    }
                }
            }
        }

        private static void writeFrame(OutputStream out, int opcode, byte[] payload) throws IOException {
            ByteArrayOutputStream frame = new ByteArrayOutputStream();
            frame.write(0x80 | opcode);
            if (payload.length < 126) {
                frame.write(payload.length);
            } else if (payload.length <= 0xFFFF) {
                frame.write(126);
                frame.write((payload.length >> 8) & 0xFF);
                frame.write(payload.length & 0xFF);
            } else {
                frame.write(127);
                for (int shift = 56; shift >= 0; shift -= 8) {
                    frame.write((int) ((payload.length & 0xFFFFFFFFL) >> shift) & 0xFF);
                }
            }
            frame.write(payload);
            out.write(frame.toByteArray());
            out.flush();
        }

        @Override
        public void close() {
            try {
                server.close();
            } catch (IOException ignored) {
            }
            Socket socket = clientSocket;
            if (socket != null) {
                try {
                    socket.close();
                } catch (IOException ignored) {
                }
            }
        }
    }
}
