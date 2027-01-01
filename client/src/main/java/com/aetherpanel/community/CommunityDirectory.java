package com.aetherpanel.community;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** Automatic cross-network discovery and signaling over public Nostr relays. */
final class CommunityDirectory implements AutoCloseable {
    private static final Logger LOGGER = LoggerFactory.getLogger(CommunityDirectory.class);
    private static final long ENTRY_TTL_MS = 45_000L;

    private final NostrProtocol.Identity identity = NostrProtocol.newIdentity();
    private final Map<String, TimedEntry> entries = new ConcurrentHashMap<>();
    // Announcement keys already logged, so a repeating host is logged once, not every 10s.
    private final java.util.Set<String> loggedAnnouncements = ConcurrentHashMap.newKeySet();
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

    void acceptEvent(NostrProtocol.Event event) {
        if (closed || event == null) {
            return;
        }
        try {
            String topic = event.topic();
            if (topic == null) {
                return;
            }
            if (!NostrProtocol.verify(event, topic)) {
                // An event for OUR topics that fails verification is worth
                // seeing: announcements are arriving but being rejected.
                if (NostrProtocol.rootTopic().equals(topic)
                        || NostrProtocol.selfTopic(identity.publicKey()).equals(topic)) {
                    LOGGER.warn("Ignored community event {} that failed verification (kind {})",
                            event.id(), event.kind());
                }
                return;
            }
            if (NostrProtocol.rootTopic().equals(topic)) {
                acceptAnnouncement(event);
            } else if (NostrProtocol.selfTopic(identity.publicKey()).equals(topic)) {
                acceptSignal(event);
            }
        } catch (RuntimeException e) {
            // Relays and other peers are untrusted input. Bad events are ignored.
            LOGGER.debug("Ignored invalid community event {}", event.id(), e);
        }
    }

    private void acceptAnnouncement(NostrProtocol.Event event) {
        // Public announcements deliberately use plaintext content; direct events
        // must never be accepted on the discovery topic.
        if (event.recipient() != null) {
            return;
        }
        NostrProtocol.Message message = NostrProtocol.Message.fromJson(event.content());
        if (message.to() != null || identity.publicKey().equals(message.from())
                || !event.pubkey().equals(message.from())) {
            return;
        }
        // One host identity has one current announcement. A restarted host gets
        // a new session, but must replace the old entry instead of duplicating it.
        // One key per panel and server: a panel running several servers must not overwrite them.
        String key = message.from() + "\n" + message.session();
        if ("bye".equals(message.type())) {
            loggedAnnouncements.remove(key);
            entries.computeIfPresent(key, (ignored, timed) ->
                    message.session() == null || timed.server().id().equals(message.session()) ? null : timed);
            return;
        }
        if (!"announce".equals(message.type()) || message.session() == null) {
            return;
        }
        long now = System.currentTimeMillis();
        // Announcements never carry a port or address. WebRTC entries connect by key and
        // session, so the port is 0 (not published) and must not be read from the message.
        CommunityServer server = new CommunityServer(message.session(), message.name(),
                message.from(), 0, now,
                NostrProtocol.announcedStatus(event.content()));
        entries.put(key, new TimedEntry(server, now + ENTRY_TTL_MS));
        if (loggedAnnouncements.add(key)) {
            LOGGER.info("Discovered panel server \"{}\" (session {})", server.name(), server.id());
        }
        serverListener.accept(server);
    }

    private void acceptSignal(NostrProtocol.Event event) {
        if (identity.publicKey().equals(event.pubkey())
                || !identity.publicKey().equals(event.recipient())) {
            return;
        }
        try {
            String plaintext = NostrProtocol.decryptDirect(identity, event);
            NostrProtocol.Message message = NostrProtocol.Message.fromJson(plaintext);
            if (!identity.publicKey().equals(message.to())
                    || !event.pubkey().equals(message.from())
                    || identity.publicKey().equals(message.from())) {
                return;
            }
            signalListener.accept(message);
        } catch (RuntimeException e) {
            LOGGER.warn("Could not process direct community signal {}", event.id(), e);
        }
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
