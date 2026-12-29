package com.aetherpanel.community;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;

/** Reads the Minecraft server-list status (players, MOTD, version, round-trip) of one server. */
final class ServerStatusQuery {
    /** A busy server can answer late; a short timeout would show it as offline. */
    private static final int TIMEOUT_MS = 5000;
    private static final int MAX_PACKET = 1 << 20;
    private static final int MOTD_MAX = 120;

    private ServerStatusQuery() {
    }

    static NostrProtocol.Status query(String host, int port) throws IOException {
        try (Socket socket = new Socket()) {
            socket.connect(new InetSocketAddress(host, port), TIMEOUT_MS);
            socket.setSoTimeout(TIMEOUT_MS);
            DataOutputStream out = new DataOutputStream(socket.getOutputStream());
            DataInputStream in = new DataInputStream(socket.getInputStream());

            ByteArrayOutputStream handshake = new ByteArrayOutputStream();
            DataOutputStream h = new DataOutputStream(handshake);
            writeVarInt(h, 0x00);
            writeVarInt(h, 0);
            writeString(h, host);
            h.writeShort(port);
            writeVarInt(h, 1);
            h.flush();
            writePacket(out, handshake.toByteArray());
            writePacket(out, new byte[] {0x00});

            Packet status = readPacket(in);
            if (status.id() != 0x00) {
                throw new IOException("unexpected status packet " + status.id());
            }
            String json = readString(status.body());

            ByteArrayOutputStream pingBody = new ByteArrayOutputStream();
            DataOutputStream p = new DataOutputStream(pingBody);
            p.writeByte(0x01);
            p.writeLong(System.nanoTime());
            p.flush();
            long started = System.nanoTime();
            writePacket(out, pingBody.toByteArray());
            readPacket(in);
            long latencyMs = (System.nanoTime() - started) / 1_000_000L;

            return parse(json, latencyMs);
        }
    }

    private static NostrProtocol.Status parse(String json, long latencyMs) {
        JsonObject root = JsonParser.parseString(json).getAsJsonObject();
        JsonObject players = root.has("players") && root.get("players").isJsonObject()
                ? root.getAsJsonObject("players") : null;
        int online = players != null && players.has("online") ? players.get("online").getAsInt() : 0;
        int max = players != null && players.has("max") ? players.get("max").getAsInt() : 0;
        JsonObject version = root.has("version") && root.get("version").isJsonObject()
                ? root.getAsJsonObject("version") : null;
        String versionName = version != null && version.has("name") ? version.get("name").getAsString() : "";
        StringBuilder motd = new StringBuilder();
        appendText(root.get("description"), motd);
        String cleanMotd = stripFormatting(motd.toString());
        if (cleanMotd.length() > MOTD_MAX) {
            cleanMotd = cleanMotd.substring(0, MOTD_MAX);
        }
        String cleanVersion = versionName.length() > 40 ? versionName.substring(0, 40) : versionName;
        return new NostrProtocol.Status(true, Math.max(0, online), Math.max(0, max), cleanMotd, cleanVersion,
                (int) Math.min(latencyMs, Integer.MAX_VALUE));
    }

    private static void appendText(JsonElement element, StringBuilder out) {
        if (element == null) {
            return;
        }
        if (element.isJsonPrimitive() && element.getAsJsonPrimitive().isString()) {
            out.append(element.getAsString());
        } else if (element.isJsonObject()) {
            JsonObject object = element.getAsJsonObject();
            if (object.has("text") && object.get("text").isJsonPrimitive()) {
                out.append(object.get("text").getAsString());
            }
            if (object.has("extra") && object.get("extra").isJsonArray()) {
                for (JsonElement part : object.getAsJsonArray("extra")) {
                    appendText(part, out);
                }
            }
        }
    }

    private static String stripFormatting(String text) {
        StringBuilder out = new StringBuilder();
        boolean skipNext = false;
        for (char c : text.toCharArray()) {
            if (skipNext) {
                skipNext = false;
            } else if (c == '\u00a7') {
                skipNext = true;
            } else if (!Character.isISOControl(c)) {
                out.append(c);
            }
        }
        return out.toString().trim();
    }

    private record Packet(int id, byte[] body) {
    }

    private static void writeVarInt(DataOutputStream out, int value) throws IOException {
        int v = value;
        while ((v & ~0x7F) != 0) {
            out.writeByte((v & 0x7F) | 0x80);
            v >>>= 7;
        }
        out.writeByte(v);
    }

    private static void writeString(DataOutputStream out, String text) throws IOException {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        writeVarInt(out, bytes.length);
        out.write(bytes);
    }

    private static void writePacket(DataOutputStream out, byte[] body) throws IOException {
        ByteArrayOutputStream frame = new ByteArrayOutputStream();
        DataOutputStream f = new DataOutputStream(frame);
        writeVarInt(f, body.length);
        f.write(body);
        f.flush();
        out.write(frame.toByteArray());
        out.flush();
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
        throw new IOException("VarInt is too long");
    }

    private static Packet readPacket(DataInputStream in) throws IOException {
        int length = readVarInt(in);
        if (length < 1 || length > MAX_PACKET) {
            throw new IOException("invalid packet length " + length);
        }
        byte[] buffer = new byte[length];
        in.readFully(buffer);
        DataInputStream body = new DataInputStream(new ByteArrayInputStream(buffer));
        int id = readVarInt(body);
        return new Packet(id, body.readAllBytes());
    }

    private static String readString(byte[] body) throws IOException {
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(body));
        int length = readVarInt(in);
        if (length < 0 || length > MAX_PACKET) {
            throw new IOException("invalid string length");
        }
        return new String(in.readNBytes(length), StandardCharsets.UTF_8);
    }
}
