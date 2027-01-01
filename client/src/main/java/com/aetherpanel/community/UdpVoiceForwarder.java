package com.aetherpanel.community;

import java.io.IOException;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Bridges a local UDP voice socket to the voice data channel.
 *
 * <p>Simple Voice Chat's client sends its UDP packets to the game server's
 * address. For a community connection that address is our loopback proxy, so
 * the voice client targets {@code 127.0.0.1:<voice port>} — exactly where
 * this forwarder listens. Packets go opaque over the data channel to the
 * host panel, which forwards them to the real voice server; replies come
 * back the same way. The voice handshake itself runs end to end between the
 * game client and the voice server.
 */
final class UdpVoiceForwarder implements AutoCloseable {
    private static final int MAX_PACKET = 8192;

    private final DatagramSocket socket;
    private volatile DatagramTransport channel;
    private final AtomicBoolean closed = new AtomicBoolean();
    private volatile InetSocketAddress peer;

    UdpVoiceForwarder(DatagramTransport channel, int port) throws IOException {
        this.channel = channel;
        this.socket = new DatagramSocket(port, InetAddress.getByName("127.0.0.1"));
        channel.setIncomingHandler(this::deliverToPlayer);
        Thread thread = new Thread(this::pump, "aether-voice-forward");
        thread.setDaemon(true);
        thread.start();
    }

    /**
     * Hands the player socket to a different transport (WebRTC data channel
     * or the e4mc voice tunnel). Packets buffered inside the previous
     * transport are lost on switch; voice clients retry authentication on
     * their own, so that costs at most one retry cycle.
     */
    void setChannel(DatagramTransport transport, boolean closePrevious) {
        DatagramTransport previous;
        synchronized (this) {
            previous = channel;
            channel = transport;
        }
        transport.setIncomingHandler(this::deliverToPlayer);
        if (closePrevious && previous != null && previous != transport) {
            previous.close();
        }
    }

    boolean isClosed() {
        return closed.get();
    }

    DatagramTransport currentChannel() {
        return channel;
    }

    /** Local voice client -> data channel. Runs on its own thread. */
    private void pump() {
        byte[] buffer = new byte[MAX_PACKET];
        DatagramPacket packet = new DatagramPacket(buffer, buffer.length);
        while (!closed.get()) {
            try {
                packet.setLength(buffer.length);
                socket.receive(packet);
            } catch (IOException e) {
                return;
            }
            peer = new InetSocketAddress(packet.getAddress(), packet.getPort());
            byte[] copy = Arrays.copyOf(buffer, packet.getLength());
            // A failed send drops this one packet; the voice client retries
            // auth and keep-alives on its own. Never let it kill forwarding.
            channel.send(copy);
        }
    }

    /** Data channel -> local voice client, at the address it last wrote from. */
    private void deliverToPlayer(byte[] data) {
        InetSocketAddress target = peer;
        if (target == null || closed.get()) {
            return;
        }
        try {
            socket.send(new DatagramPacket(data, data.length, target));
        } catch (IOException ignored) {
            // The voice client socket is gone; the next packet re-learns its address.
        }
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        socket.close();
    }
}
