package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;

class E4mcProxyTest {
    private static final String DOMAIN = "word-word.eu.e4mc.link";

    /** Builds a handshake payload the way the game client sends it to a loopback port. */
    private static byte[] handshakePayload(int protocol, String address, int port, int nextState) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        writeVarInt(out, 0);
        writeVarInt(out, protocol);
        byte[] addressBytes = address.getBytes(StandardCharsets.UTF_8);
        writeVarInt(out, addressBytes.length);
        out.write(addressBytes, 0, addressBytes.length);
        out.write((port >>> 8) & 0xFF);
        out.write(port & 0xFF);
        writeVarInt(out, nextState);
        return out.toByteArray();
    }

    private static void writeVarInt(ByteArrayOutputStream out, int value) {
        while ((value & ~0x7F) != 0) {
            out.write((value & 0x7F) | 0x80);
            value >>>= 7;
        }
        out.write(value & 0x7F);
    }

    /** Reads back a framed packet: {payloadLength, address, port, nextState}. */
    private static Object[] parseFramed(byte[] framed) {
        int[] pos = {0};
        int length = readVarInt(framed, pos);
        assertEquals(framed.length - pos[0], length, "frame length prefix");
        assertEquals(0, readVarInt(framed, pos), "packet id");
        int protocol = readVarInt(framed, pos);
        int addressLength = readVarInt(framed, pos);
        String address = new String(framed, pos[0], addressLength, StandardCharsets.UTF_8);
        pos[0] += addressLength;
        int port = ((framed[pos[0]] & 0xFF) << 8) | (framed[pos[0] + 1] & 0xFF);
        pos[0] += 2;
        int nextState = readVarInt(framed, pos);
        assertEquals(framed.length, pos[0], "no trailing bytes");
        return new Object[]{protocol, address, port, nextState};
    }

    private static int readVarInt(byte[] bytes, int[] pos) {
        int value = 0;
        for (int shift = 0; shift < 35; shift += 7) {
            int b = bytes[pos[0]++] & 0xFF;
            value |= (b & 0x7F) << shift;
            if ((b & 0x80) == 0) {
                return value;
            }
        }
        throw new IllegalArgumentException("varint too long");
    }

    @Test
    void handshakeAddressIsRewrittenToTheRelayDomain() {
        byte[] payload = handshakePayload(767, "127.0.0.1", 54321, 2);
        byte[] framed = E4mcProxy.rewriteHandshake(payload, DOMAIN);
        Object[] parsed = parseFramed(framed);
        assertEquals(767, parsed[0], "protocol version preserved");
        assertEquals(DOMAIN, parsed[1], "address becomes the relay domain");
        assertEquals(54321, parsed[2], "port preserved");
        assertEquals(2, parsed[3], "next state preserved");
    }

    @Test
    void statusHandshakeKeepsNextStateOne() {
        byte[] payload = handshakePayload(47, "localhost", 25565, 1);
        Object[] parsed = parseFramed(E4mcProxy.rewriteHandshake(payload, DOMAIN));
        assertEquals(DOMAIN, parsed[1]);
        assertEquals(1, parsed[3]);
    }

    @Test
    void nonHandshakePayloadsAreLeftAlone() {
        // A login-start-like packet (id 0x00 is handshake, anything else is not
        // ours to touch) and plain garbage both pass through as null here;
        // the proxy forwards them unrewritten.
        assertNull(E4mcProxy.rewriteHandshake(new byte[]{0x01, 0x02, 0x03}, DOMAIN));
        assertNull(E4mcProxy.rewriteHandshake(new byte[]{0x00}, DOMAIN));
        assertNull(E4mcProxy.rewriteHandshake(new byte[0], DOMAIN));
    }

    @Test
    void framingRoundTrips() {
        byte[] payload = handshakePayload(767, "mc.example.org", 25565, 2);
        assertArrayEquals(E4mcProxy.frame(payload), framed(payload));
    }

    private static byte[] framed(byte[] payload) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        writeVarInt(out, payload.length);
        out.write(payload, 0, payload.length);
        return out.toByteArray();
    }
}
