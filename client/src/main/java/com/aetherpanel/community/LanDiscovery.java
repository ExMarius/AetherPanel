package com.aetherpanel.community;

import com.google.gson.Gson;

import java.io.IOException;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetSocketAddress;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Receives automatic community announcements from panels on the same LAN.
 * Entries expire shortly after a panel stops broadcasting them.
 */
public final class LanDiscovery implements AutoCloseable {
    public static final int PORT = 47823;
    private static final long ENTRY_TTL_MS = 20_000L;
    private static final int MAX_PACKET_SIZE = 8192;
    private static final Gson GSON = new Gson();

    private final DatagramSocket socket;
    private final Map<String, TimedEntry> entries = new ConcurrentHashMap<>();
    private volatile boolean running = true;

    private LanDiscovery(DatagramSocket socket) {
        this.socket = socket;
    }

    public static LanDiscovery start() {
        try {
            DatagramSocket socket = new DatagramSocket(null);
            socket.setReuseAddress(true);
            socket.bind(new InetSocketAddress(PORT));
            socket.setSoTimeout(1000);
            LanDiscovery discovery = new LanDiscovery(socket);
            Thread.ofVirtual().name("aether-community-discovery").start(discovery::receive);
            return discovery;
        } catch (IOException e) {
            return null;
        }
    }

    public List<RegistryClient.ServerEntry> entries() {
        long now = System.currentTimeMillis();
        entries.entrySet().removeIf(item -> item.getValue().expiresAt() <= now);
        List<RegistryClient.ServerEntry> result = new ArrayList<>();
        for (TimedEntry item : entries.values()) {
            result.add(item.entry());
        }
        return List.copyOf(result);
    }

    private void receive() {
        while (running) {
            byte[] buffer = new byte[MAX_PACKET_SIZE];
            DatagramPacket packet = new DatagramPacket(buffer, buffer.length);
            try {
                socket.receive(packet);
            } catch (SocketTimeoutException e) {
                continue;
            } catch (IOException e) {
                if (running) {
                    running = false;
                }
                break;
            }
            String json = new String(packet.getData(), packet.getOffset(), packet.getLength(),
                    StandardCharsets.UTF_8);
            try {
                accept(parse(json));
            } catch (RuntimeException ignored) {
                // Ignore malformed or oversized network datagrams.
            }
        }
    }

    static DiscoveryMessage parse(String json) {
        return GSON.fromJson(json, DiscoveryMessage.class);
    }

    private void accept(DiscoveryMessage message) {
        if (message == null || message.panel == null || message.panel.isBlank()
                || message.action == null || message.entry == null || !valid(message.entry)) {
            return;
        }
        String key = message.panel + "\n" + message.entry.id();
        if ("delete".equals(message.action)) {
            entries.remove(key);
        } else if ("put".equals(message.action)) {
            entries.put(key, new TimedEntry(message.entry,
                    System.currentTimeMillis() + ENTRY_TTL_MS));
        }
    }

    private static boolean valid(RegistryClient.ServerEntry entry) {
        return entry.id() != null && !entry.id().isBlank()
                && entry.name() != null && !entry.name().isBlank() && entry.name().length() <= 80
                && entry.address() != null
                && (WebRtcAddress.isValid(entry.address()) || entry.address().length() >= 12)
                && RegistryClient.validAddressAndPort(entry.address(), entry.port());
    }

    @Override
    public void close() {
        running = false;
        socket.close();
    }

    private record TimedEntry(RegistryClient.ServerEntry entry, long expiresAt) {
    }

    /** JSON shape shared with the Rust panel broadcaster. */
    static final class DiscoveryMessage {
        String panel;
        String action;
        RegistryClient.ServerEntry entry;
    }
}
