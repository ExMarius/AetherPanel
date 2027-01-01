package com.aetherpanel.community;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Voice datagrams over the e4mc relay tunnel. Opens a second guest
 * connection to the same relay domain with a status-type handshake (the
 * relay routes by that handshake and forwards plain bytes to the host
 * panel), then a magic frame; the panel demultiplexes the stream by the
 * magic and relays each framed packet to the local voice server. This is
 * what lets voice work when the game rides e4mc: no WebRTC path, no TURN,
 * just the one outbound tunnel the host already keeps open.
 *
 * Framing on this stream is VarInt length + payload, in both directions.
 */
final class E4mcVoiceChannel implements DatagramTransport {
    private static final Logger LOGGER = LoggerFactory.getLogger(E4mcVoiceChannel.class);
    /** Must match `VOICE_MAGIC` in the panel's e4mc module. */
    private static final byte[] MAGIC = "AETHER-VOICE-1".getBytes(StandardCharsets.UTF_8);
    private static final int MAX_FRAME = 16384;

    private final Socket socket;
    private final OutputStream out;
    private final AtomicBoolean closed = new AtomicBoolean();
    private final CompletableFuture<Void> open = new CompletableFuture<>();
    private volatile Consumer<byte[]> incoming;

    E4mcVoiceChannel(String domain) throws IOException {
        socket = E4mcProxy.connectRelay(domain);
        out = socket.getOutputStream();
        writeFrame(handshakePayload(domain));
        writeFrame(MAGIC);
        open.complete(null);
        Thread reader = new Thread(this::readLoop, "aether-e4mc-voice");
        reader.setDaemon(true);
        reader.start();
    }

    /** A status handshake addressed to the relay domain (next-state 1). */
    private static byte[] handshakePayload(String domain) {
        ByteArrayOutputStream payload = new ByteArrayOutputStream();
        E4mcProxy.writeVarInt(payload, 0);
        E4mcProxy.writeVarInt(payload, 767);
        byte[] domainBytes = domain.getBytes(StandardCharsets.UTF_8);
        E4mcProxy.writeVarInt(payload, domainBytes.length);
        payload.write(domainBytes, 0, domainBytes.length);
        payload.write((E4mcProxy.RELAY_PORT >>> 8) & 0xFF);
        payload.write(E4mcProxy.RELAY_PORT & 0xFF);
        E4mcProxy.writeVarInt(payload, 1);
        return payload.toByteArray();
    }

    @Override
    public boolean send(byte[] data) {
        if (closed.get()) {
            return false;
        }
        synchronized (out) {
            try {
                writeFrameLocked(data);
                out.flush();
                return true;
            } catch (IOException e) {
                return false;
            }
        }
    }

    private void writeFrame(byte[] payload) throws IOException {
        synchronized (out) {
            writeFrameLocked(payload);
            out.flush();
        }
    }

    private void writeFrameLocked(byte[] payload) throws IOException {
        ByteArrayOutputStream framed = new ByteArrayOutputStream(payload.length + 2);
        E4mcProxy.writeVarInt(framed, payload.length);
        framed.write(payload, 0, payload.length);
        out.write(framed.toByteArray());
    }

    @Override
    public void setIncomingHandler(Consumer<byte[]> handler) {
        incoming = handler;
    }

    @Override
    public CompletableFuture<Void> open() {
        return open;
    }

    private void readLoop() {
        try {
            InputStream in = socket.getInputStream();
            while (!closed.get()) {
                byte[] payload = readFrame(in);
                if (payload == null) {
                    break;
                }
                Consumer<byte[]> handler = incoming;
                if (handler != null) {
                    handler.accept(payload);
                }
            }
        } catch (IOException ignored) {
            // Socket closed locally or by the relay; voice simply stops.
        } finally {
            if (!closed.get()) {
                LOGGER.debug("e4mc voice stream ended; voice via relay is unavailable");
            }
        }
    }

    private byte[] readFrame(InputStream in) throws IOException {
        int length = 0;
        int shift = 0;
        int b;
        while (true) {
            b = in.read();
            if (b < 0) {
                return null;
            }
            length |= (b & 0x7F) << shift;
            shift += 7;
            if ((b & 0x80) == 0) {
                break;
            }
            if (shift > 28) {
                return null;
            }
        }
        if (length < 0 || length > MAX_FRAME) {
            return null;
        }
        byte[] payload = in.readNBytes(length);
        if (payload.length != length) {
            return null;
        }
        return payload;
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        try {
            socket.close();
        } catch (IOException ignored) {
        }
    }
}
