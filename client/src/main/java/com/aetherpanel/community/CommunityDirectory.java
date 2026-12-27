package com.aetherpanel.community;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Consumer;

/** Automatic cross-network discovery and signaling over public Nostr relays. */
final class CommunityDirectory implements AutoCloseable {
    private static final long ENTRY_TTL_MS = 45_000L;

    private final NostrProtocol.Identity identity = NostrProtocol.newIdentity();
    private final Map<String, TimedEntry> entries = new ConcurrentHashMap<>();
    private final NostrRelay relay;
    private final Consumer<CommunityServer> serverListener;
    private final Consumer<NostrProtocol.Message> signalListener;
    private volatile boolean closed;

    CommunityDirectory(Consumer<CommunityServer> serverListener,
                       Consumer<NostrProtocol.Message> signalListener,
                       Consumer<String> errorListener) {
        this.serverListener = serverListener;
        this.signalListener = signalListener;
        this.relay = new NostrRelay(identity, this::acceptEvent, errorListener);
    }

    NostrProtocol.Identity identity() {
        return identity;
    }

    NostrRelay relay() {
        return relay;
    }

    List<CommunityServer> entries() {
        long now = System.currentTimeMillis();
        entries.entrySet().removeIf(item -> item.getValue().expiresAt() <= now);
        List<CommunityServer> result = new ArrayList<>();
        for (TimedEntry entry : entries.values()) {
            result.add(entry.server());
        }
        result.sort(Comparator.comparing(CommunityServer::name, String.CASE_INSENSITIVE_ORDER)
                .thenComparing(CommunityServer::id));
        return List.copyOf(result);
    }

    private void acceptEvent(NostrProtocol.Event event) {
        if (closed || event == null) {
            return;
        }
        try {
            String topic = event.topic();
            if (topic == null || !NostrProtocol.verify(event, topic)) {
                return;
            }
            if (NostrProtocol.rootTopic().equals(topic)) {
                acceptAnnouncement(event);
            } else if (NostrProtocol.selfTopic(identity.publicKey()).equals(topic)) {
                acceptSignal(event);
            }
        } catch (RuntimeException ignored) {
            // Relays and other peers are untrusted input. Bad events are ignored.
        }
    }

    private void acceptAnnouncement(NostrProtocol.Event event) {
        // Public announcements deliberately use plaintext content; direct events
        // must never be accepted on the discovery topic.
        if (event.recipient() != null) {
            return;
        }
        NostrProtocol.Message message = NostrProtocol.Message.fromJson(event.content());
        if (!"announce".equals(message.type()) || message.to() != null
                || identity.publicKey().equals(message.from())
                || !event.pubkey().equals(message.from())) {
            return;
        }
        long now = System.currentTimeMillis();
        CommunityServer server = new CommunityServer(message.session(), message.name(),
                message.from(), message.port(), now);
        entries.put(message.from() + ":" + message.session(),
                new TimedEntry(server, now + ENTRY_TTL_MS));
        serverListener.accept(server);
    }

    private void acceptSignal(NostrProtocol.Event event) {
        if (identity.publicKey().equals(event.pubkey())
                || !identity.publicKey().equals(event.recipient())) {
            return;
        }
        String plaintext = NostrProtocol.decryptDirect(identity, event);
        NostrProtocol.Message message = NostrProtocol.Message.fromJson(plaintext);
        if (!identity.publicKey().equals(message.to())
                || !event.pubkey().equals(message.from())
                || identity.publicKey().equals(message.from())) {
            return;
        }
        signalListener.accept(message);
    }

    @Override
    public void close() {
        if (closed) {
            return;
        }
        closed = true;
        relay.close();
        entries.clear();
    }

    private record TimedEntry(CommunityServer server, long expiresAt) {
    }
}
