package com.aetherpanel.community;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * Java client (the Fabric mod's connection code) <-> the panel's WebRTC host.
 *
 * CI starts a relay, the panel binary in bridge self-test mode and a Minecraft
 * status stub. This test offers a connection to the listed server, sends a
 * Minecraft status ping through the data channel and checks the answer comes back.
 * It also checks that an unknown server is refused with a clear message, and that the
 * relay-stream fallback transport (used when no direct WebRTC path exists) carries the
 * same status ping to the stub.
 * It runs on one machine: it does not show that the path works between networks.
 */
class PanelBridgeTest {
    private static final long TIMEOUT_SECONDS = 90;
    private static final String LISTED_SESSION = "selftest";
    private static final String STUB_TEXT = "AetherCI status stub";

    @Test
    void statusPingReachesTheStubThroughThePanelHost() throws Exception {
        String relayUrl = System.getenv("AETHER_INTEROP_RELAY");
        String peerFile = System.getenv("AETHER_PANEL_PEER_FILE");
        Assumptions.assumeTrue(relayUrl != null && !relayUrl.isBlank()
                && peerFile != null && !peerFile.isBlank(), "bridge relay and panel key file are not set");
        String panelKey = awaitPanelKey(Path.of(peerFile));

        try (Session session = new Session(relayUrl)) {
            System.out.println("[bridge-test] ping case: offering to the listed test server");
            CommunityClientConnection connection = session.connect(
                    new CommunityServer(LISTED_SESSION, "CI test server", panelKey, 25565, System.currentTimeMillis()));
            try {
                int localPort = connection.ready().get(TIMEOUT_SECONDS, TimeUnit.SECONDS);
                assertPingRoundTrip(localPort);
            } finally {
                connection.close();
                // The bye is sent asynchronously; give it a moment before the relay socket closes.
                Thread.sleep(1000);
            }
        }
    }

    @Test
    void relayStreamReachesTheStubThroughThePanelHost() throws Exception {
        String relayUrl = System.getenv("AETHER_INTEROP_RELAY");
        String peerFile = System.getenv("AETHER_PANEL_PEER_FILE");
        Assumptions.assumeTrue(relayUrl != null && !relayUrl.isBlank()
                && peerFile != null && !peerFile.isBlank(), "bridge relay and panel key file are not set");
        String panelKey = awaitPanelKey(Path.of(peerFile));

        try (Session session = new Session(relayUrl)) {
            System.out.println("[bridge-test] stream case: opening the relay stream to the listed test server");
            RelayStreamConnection connection = session.connectStream(
                    new CommunityServer(LISTED_SESSION, "CI test server", panelKey, 25565, System.currentTimeMillis()));
            try {
                int localPort = connection.ready().get(TIMEOUT_SECONDS, TimeUnit.SECONDS);
                assertPingRoundTrip(localPort);
            } finally {
                connection.close();
                // The bye is sent asynchronously; give it a moment before the relay socket closes.
                Thread.sleep(1000);
            }
        }
    }

    @Test
    void voiceDatagramsRoundTripThroughThePanelHost() throws Exception {
        String relayUrl = System.getenv("AETHER_INTEROP_RELAY");
        String peerFile = System.getenv("AETHER_PANEL_PEER_FILE");
        Assumptions.assumeTrue(relayUrl != null && !relayUrl.isBlank()
                && peerFile != null && !peerFile.isBlank(), "bridge relay and panel key file are not set");
        String panelKey = awaitPanelKey(Path.of(peerFile));

        // The client's voice forwarder listens on 24554 here; the panel bridge
        // forwards to 24555 (AETHER_VOICE_PORT in CI), where this echo stub
        // stands in for the voice server.
        System.setProperty("aether.voice.port", "24554");
        try (DatagramSocket echo = new DatagramSocket(24555, InetAddress.getByName("127.0.0.1"))) {
            Thread echoThread = new Thread(() -> {
                byte[] buffer = new byte[4096];
                DatagramPacket packet = new DatagramPacket(buffer, buffer.length);
                while (!echo.isClosed()) {
                    try {
                        packet.setLength(buffer.length);
                        echo.receive(packet);
                        echo.send(new DatagramPacket(packet.getData(), packet.getLength(),
                                packet.getAddress(), packet.getPort()));
                    } catch (IOException e) {
                        return;
                    }
                }
            }, "aether-voice-echo-stub");
            echoThread.setDaemon(true);
            echoThread.start();
            try (Session session = new Session(relayUrl)) {
                System.out.println("[bridge-test] voice case: echoing a datagram through the panel host");
                CommunityClientConnection connection = session.connect(
                        new CommunityServer(LISTED_SESSION, "CI test server", panelKey, 25565, System.currentTimeMillis()));
                try {
                    connection.ready().get(TIMEOUT_SECONDS, TimeUnit.SECONDS);
                    assertVoiceEchoRoundTrip();
                } finally {
                    connection.close();
                    Thread.sleep(1000);
                }
            }
        } finally {
            System.clearProperty("aether.voice.port");
        }
    }

    private static void assertVoiceEchoRoundTrip() throws IOException {
        byte[] payload = "aether-voice-echo".getBytes(StandardCharsets.UTF_8);
        long deadline = System.currentTimeMillis() + TimeUnit.SECONDS.toMillis(30);
        try (DatagramSocket client = new DatagramSocket(0, InetAddress.getByName("127.0.0.1"))) {
            client.setSoTimeout(2000);
            // The voice channel opens just after the game channel; resend until the
            // forwarder is up, like a real voice client re-authenticating.
            while (System.currentTimeMillis() < deadline) {
                client.send(new DatagramPacket(payload, payload.length,
                        InetAddress.getByName("127.0.0.1"), 24554));
                byte[] buffer = new byte[4096];
                DatagramPacket reply = new DatagramPacket(buffer, buffer.length);
                try {
                    client.receive(reply);
                    String echoed = new String(reply.getData(), 0, reply.getLength(), StandardCharsets.UTF_8);
                    assertEquals("aether-voice-echo", echoed, "voice datagram echo");
                    return;
                } catch (SocketTimeoutException ignored) {
                }
            }
        }
        org.junit.jupiter.api.Assertions.fail("voice datagram did not round-trip within 30 s");
    }

    @Test
    void joinThroughFallbackConnectionReachesTheStub() throws Exception {
        String relayUrl = System.getenv("AETHER_INTEROP_RELAY");
        String peerFile = System.getenv("AETHER_PANEL_PEER_FILE");
        Assumptions.assumeTrue(relayUrl != null && !relayUrl.isBlank()
                && peerFile != null && !peerFile.isBlank(), "bridge relay and panel key file are not set");
        String panelKey = awaitPanelKey(Path.of(peerFile));

        String previousE4mc = System.getProperty("aether.e4mc");
        System.setProperty("aether.e4mc", "off");
        try (Session session = new Session(relayUrl)) {
            System.out.println("[bridge-test] fallback case: joining through the fallback connection");
            FallbackJoinConnection connection = session.connectFallback(
                    new CommunityServer(LISTED_SESSION, "CI test server", panelKey, 25565, System.currentTimeMillis()));
            try {
                int localPort = connection.ready().get(TIMEOUT_SECONDS, TimeUnit.SECONDS);
                assertPingRoundTrip(localPort);
            } finally {
                connection.close();
                Thread.sleep(1000);
            }
        } finally {
            if (previousE4mc == null) {
                System.clearProperty("aether.e4mc");
            } else {
                System.setProperty("aether.e4mc", previousE4mc);
            }
        }
    }

    @Test
    void unknownServerIsRefusedWithAClearMessage() throws Exception {
        String relayUrl = System.getenv("AETHER_INTEROP_RELAY");
        String peerFile = System.getenv("AETHER_PANEL_PEER_FILE");
        Assumptions.assumeTrue(relayUrl != null && !relayUrl.isBlank()
                && peerFile != null && !peerFile.isBlank(), "bridge relay and panel key file are not set");
        String panelKey = awaitPanelKey(Path.of(peerFile));

        try (Session session = new Session(relayUrl)) {
            System.out.println("[bridge-test] refusal case: offering to an unlisted server");
            CommunityClientConnection connection = session.connect(
                    new CommunityServer("not-listed", "Offline server", panelKey, 25565, System.currentTimeMillis()));
            try {
                String message;
                try {
                    connection.ready().get(TIMEOUT_SECONDS, TimeUnit.SECONDS);
                    org.junit.jupiter.api.Assertions.fail("the offer to an unlisted server was accepted");
                    return;
                } catch (ExecutionException failure) {
                    message = String.valueOf(failure.getCause().getMessage());
                } catch (java.util.concurrent.TimeoutException timeout) {
                    org.junit.jupiter.api.Assertions.fail("no refusal or answer within " + TIMEOUT_SECONDS
                            + " s: " + connection.diagnostics());
                    return;
                }
                assertTrue(message.contains("offline or not listed"), message);
            } finally {
                connection.close();
            }
        }
    }

    private static void assertPingRoundTrip(int localPort) throws IOException {
        try (Socket socket = new Socket("127.0.0.1", localPort)) {
            socket.setSoTimeout((int) TimeUnit.SECONDS.toMillis(30));
            OutputStream out = socket.getOutputStream();
            DataInputStream in = new DataInputStream(socket.getInputStream());

            // Handshake (next state 1 = status), status request, then a ping with a payload.
            System.out.println("[bridge-test] local port connected, sending status ping");
            out.write(packet(varint(0), varint(767), string("localhost"), new byte[]{0x63, (byte) 0xDD}, varint(1)));
            out.write(packet(varint(0)));
            out.write(packet(varint(1), longBytes(4242L)));
            out.flush();
            System.out.println("[bridge-test] ping sent");

            byte[] statusBody = readPacket(in);
            DataInputStream status = new DataInputStream(new ByteArrayInputStream(statusBody));
            assertEquals(0, readVarInt(status), "status packet id");
            String json = readString(status);
            JsonObject object = JsonParser.parseString(json).getAsJsonObject();
            assertEquals(STUB_TEXT, object.getAsJsonObject("description").get("text").getAsString());

            byte[] pongBody = readPacket(in);
            DataInputStream pong = new DataInputStream(new ByteArrayInputStream(pongBody));
            assertEquals(1, readVarInt(pong), "pong packet id");
            assertEquals(4242L, pong.readLong(), "pong payload");
        }
    }

    private static String awaitPanelKey(Path file) throws Exception {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(TIMEOUT_SECONDS);
        while (System.nanoTime() < deadline) {
            if (Files.isRegularFile(file)) {
                String key = Files.readString(file).trim();
                if (key.matches("[0-9a-f]{64}")) {
                    return key;
                }
            }
            Thread.sleep(250);
        }
        throw new IllegalStateException("panel public key not written to " + file);
    }

    /** Relay and signaling for one test, built from the mod's own classes. */
    private static final class Session implements AutoCloseable {
        private final CommunityDirectory directory;
        private final Object lock = new Object();
        private final List<NostrProtocol.Message> early = new ArrayList<>();
        private JoinConnection connection;

        Session(String relayUrl) {
            System.setProperty("aether.nostr.relays", relayUrl);
            this.directory = new CommunityDirectory(server -> { }, this::route, error -> { });
        }

        CommunityClientConnection connect(CommunityServer server) throws IOException {
            CommunityClientConnection created = new CommunityClientConnection(
                    directory.identity(), directory.relay(), server, error -> { });
            synchronized (lock) {
                connection = created;
                for (NostrProtocol.Message message : early) {
                    created.handleSignal(message);
                }
                early.clear();
            }
            return created;
        }

        FallbackJoinConnection connectFallback(CommunityServer server) throws IOException {
            FallbackJoinConnection created = new FallbackJoinConnection(
                    directory.identity(), directory.relay(), server, error -> { });
            synchronized (lock) {
                connection = created;
                for (NostrProtocol.Message message : early) {
                    created.handleSignal(message);
                }
                early.clear();
            }
            return created;
        }

        RelayStreamConnection connectStream(CommunityServer server) {
            RelayStreamConnection created = new RelayStreamConnection(
                    directory.identity(), directory.relay(), server, error -> { });
            synchronized (lock) {
                connection = created;
                for (NostrProtocol.Message message : early) {
                    created.handleSignal(message);
                }
                early.clear();
            }
            return created;
        }

        private void route(NostrProtocol.Message message) {
            System.out.println("[bridge-test] signal " + message.type() + " from host");
            synchronized (lock) {
                if (connection == null) {
                    early.add(message);
                } else {
                    connection.handleSignal(message);
                }
            }
        }

        @Override
        public void close() {
            synchronized (lock) {
                if (connection != null) {
                    connection.close();
                }
            }
            directory.close();
        }
    }

    private static byte[] readPacket(DataInputStream in) throws IOException {
        int length = readVarInt(in);
        assertTrue(length > 0 && length < 65536, "packet length " + length);
        return in.readNBytes(length);
    }

    private static int readVarInt(DataInputStream in) throws IOException {
        int value = 0;
        for (int shift = 0; shift < 35; shift += 7) {
            int b = in.readUnsignedByte();
            value |= (b & 0x7F) << shift;
            if ((b & 0x80) == 0) {
                return value;
            }
        }
        throw new IOException("VarInt too long");
    }

    private static String readString(DataInputStream in) throws IOException {
        int length = readVarInt(in);
        return new String(in.readNBytes(length), StandardCharsets.UTF_8);
    }

    private static byte[] varint(int value) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        int remaining = value;
        while (true) {
            if ((remaining & ~0x7F) == 0) {
                out.write(remaining);
                return out.toByteArray();
            }
            out.write((remaining & 0x7F) | 0x80);
            remaining >>>= 7;
        }
    }

    private static byte[] string(String text) {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        return concat(varint(bytes.length), bytes);
    }

    private static byte[] longBytes(long value) {
        byte[] out = new byte[8];
        for (int i = 0; i < 8; i++) {
            out[i] = (byte) (value >>> (56 - 8 * i));
        }
        return out;
    }

    private static byte[] packet(byte[]... parts) {
        byte[] body = concat(parts);
        return concat(varint(body.length), body);
    }

    private static byte[] concat(byte[]... parts) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (byte[] part : parts) {
            out.writeBytes(part);
        }
        return out.toByteArray();
    }
}
