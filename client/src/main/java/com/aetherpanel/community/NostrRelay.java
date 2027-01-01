package com.aetherpanel.community;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.WebSocket;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionStage;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/** A small Nostr relay pool. No account, API key or external signaling service is required. */
public final class NostrRelay implements AutoCloseable {
    private static final Logger LOGGER = LoggerFactory.getLogger(NostrRelay.class);
    // Six independent public relays: discovery only needs ONE relay reachable
    // from both the host and the client. With three, a network that times out
    // on two of them (seen in the field) left no working path at all.
    private static final List<String> DEFAULT_RELAYS = List.of(
            "wss://nos.lol", "wss://relay.damus.io", "wss://relay.primal.net",
            "wss://relay.snort.social", "wss://relay.nostr.net", "wss://nostr-pub.wellorder.net",
            "wss://offchain.pub", "wss://nostr.bitcoiner.social");
    private static final int MAX_PENDING_EVENTS = 256;
    private static final int MAX_EVENTS_IN_MEMORY = 16 * 1024;

    private final NostrProtocol.Identity identity;
    private final Consumer<NostrProtocol.Event> eventListener;
    private final Consumer<String> errorListener;
    private final Set<String> seen = ConcurrentHashMap.newKeySet();
    private final ScheduledExecutorService scheduler;
    private final List<RelayConnection> connections;
    private volatile boolean closed;
    private final CompletableFuture<Void> selfSubscribed = new CompletableFuture<>();

    public NostrRelay(NostrProtocol.Identity identity, Consumer<NostrProtocol.Event> eventListener,
                      Consumer<String> errorListener) {
        this(identity, configuredRelays(), eventListener, errorListener);
    }

    NostrRelay(NostrProtocol.Identity identity, List<String> relayUrls,
               Consumer<NostrProtocol.Event> eventListener, Consumer<String> errorListener) {
        this.identity = identity;
        this.eventListener = eventListener;
        this.errorListener = errorListener;
        this.scheduler = Executors.newSingleThreadScheduledExecutor(new DaemonThreadFactory());
        this.connections = relayUrls.stream().map(RelayConnection::new).toList();
        for (RelayConnection connection : connections) {
            connection.connect();
        }
    }

    /** Parses a comma-separated list of WebSocket relay URLs. */
    static List<String> parseRelayUrls(String value) {
        if (value == null || value.isBlank()) {
            return DEFAULT_RELAYS;
        }
        List<String> parsed = new ArrayList<>();
        for (String item : value.split(",")) {
            String url = item.trim();
            if (url.isEmpty()) {
                continue;
            }
            final URI uri;
            try {
                uri = URI.create(url);
            } catch (IllegalArgumentException e) {
                throw new IllegalArgumentException("Invalid Nostr relay URL: " + url, e);
            }
            String scheme = uri.getScheme();
            if (uri.getHost() == null || !("ws".equals(scheme) || "wss".equals(scheme))) {
                throw new IllegalArgumentException(
                        "Nostr relay URL must use ws:// or wss://: " + url);
            }
            parsed.add(url);
        }
        if (parsed.isEmpty()) {
            throw new IllegalArgumentException("At least one Nostr relay URL is required");
        }
        return List.copyOf(parsed);
    }

    private static List<String> configuredRelays() {
        String value = System.getProperty("aether.nostr.relays");
        if (value == null || value.isBlank()) {
            value = System.getenv("AETHER_NOSTR_RELAYS");
        }
        return parseRelayUrls(value);
    }

    public void publish(NostrProtocol.Event event) {
        if (closed || event == null) {
            return;
        }
        JsonArray message = new JsonArray();
        message.add("EVENT");
        message.add(event.toJson());
        String json = message.toString();
        for (RelayConnection connection : connections) {
            connection.publish(json);
        }
    }

    /**
     * Completes when a relay confirms the subscription to this client's own topic (EOSE).
     * An offer sent before that can miss the answer or a refusal.
     */
    public CompletableFuture<Void> selfSubscribed() {
        return selfSubscribed;
    }

    /** Test diagnostics: connection state of every configured relay. */
    String diagnostics() {
        StringBuilder text = new StringBuilder();
        for (RelayConnection connection : connections) {
            text.append(connection.diagnostics()).append(' ');
        }
        return text.toString().trim();
    }

    private void accept(String json) {
        if (closed) {
            return;
        }
        if (json.startsWith("[\"OK\"")) {
            try {
                JsonArray ok = JsonParser.parseString(json).getAsJsonArray();
                if (ok.size() >= 3 && !ok.get(2).getAsBoolean()) {
                    LOGGER.warn("Nostr relay rejected a published event: {}",
                            ok.size() >= 4 ? ok.get(3).getAsString() : json);
                }
            } catch (RuntimeException ignored) {
                // Not a well-formed OK frame; nothing to log.
            }
            return;
        }
        if (isSelfEndOfStoredEvents(json)) {
            selfSubscribed.complete(null);
            return;
        }
        try {
            NostrProtocol.Event event = parseRelayEvent(json);
            if (event == null || !seen.add(event.id())) {
                return;
            }
            if (seen.size() > MAX_EVENTS_IN_MEMORY) {
                seen.clear();
                seen.add(event.id());
            }
            eventListener.accept(event);
        } catch (RuntimeException ignored) {
            // Relays are untrusted input; malformed events must not affect the game thread.
        }
    }

    /** Parses the relay-to-client EVENT envelope: ["EVENT", subscription, event]. */
    static NostrProtocol.Event parseRelayEvent(String json) {
        if (json == null || json.length() > 128 * 1024) {
            return null;
        }
        try {
            JsonArray message = JsonParser.parseString(json).getAsJsonArray();
            if (message.size() != 3 || !"EVENT".equals(message.get(0).getAsString())
                    || !message.get(2).isJsonObject()) {
                return null;
            }
            NostrProtocol.Event event = NostrProtocol.parseEvent(message.get(2).getAsJsonObject().toString());
            if (event.topic() == null || !NostrProtocol.verify(event, event.topic())) {
                return null;
            }
            return event;
        } catch (RuntimeException ignored) {
            return null;
        }
    }

    /** Relay-to-client EOSE for the subscription named "...-self" (see RelayConnection.subscribe). */
    static boolean isSelfEndOfStoredEvents(String json) {
        if (json == null || json.length() > 1024) {
            return false;
        }
        try {
            JsonArray message = JsonParser.parseString(json).getAsJsonArray();
            return message.size() == 2 && "EOSE".equals(message.get(0).getAsString())
                    && message.get(1).getAsString().endsWith("-self");
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    private void reportError(String message) {
        if (!closed && errorListener != null) {
            errorListener.accept(message);
        }
    }

    @Override
    public void close() {
        if (closed) {
            return;
        }
        closed = true;
        scheduler.shutdownNow();
        for (RelayConnection connection : connections) {
            connection.close();
        }
        seen.clear();
    }

    private final class RelayConnection implements WebSocket.Listener {
        private final String url;
        private final HttpClient client = HttpClient.newBuilder()
                .connectTimeout(Duration.ofSeconds(10))
                .build();
        // Outgoing frames, sent one at a time. A WebSocket must not get a second sendText
        // while the previous one is still in flight, or the second frame is lost.
        private final ConcurrentLinkedQueue<String> outbox = new ConcurrentLinkedQueue<>();
        private final AtomicBoolean sending = new AtomicBoolean();
        private final AtomicBoolean reconnectScheduled = new AtomicBoolean();
        // One warning per outage instead of one per reconnect attempt (every ~12s).
        private final AtomicBoolean failureLogged = new AtomicBoolean();
        private volatile WebSocket socket;
        private volatile boolean connectionClosed;
        private StringBuilder fragmented = new StringBuilder();
        private long generation;

        private RelayConnection(String url) {
            this.url = url;
        }

        private synchronized void connect() {
            if (closed || connectionClosed) {
                return;
            }
            long current = ++generation;
            client.newWebSocketBuilder()
                    .connectTimeout(Duration.ofSeconds(10))
                    .buildAsync(URI.create(url), this)
                    .whenComplete((webSocket, error) -> {
                        if (current != generation || closed || connectionClosed) {
                            if (webSocket != null) {
                                webSocket.abort();
                            }
                            return;
                        }
                        if (error != null) {
                            if (failureLogged.compareAndSet(false, true)) {
                                LOGGER.warn("Nostr relay unreachable: {} ({})", url, rootMessage(error));
                            }
                            scheduleReconnect();
                            return;
                        }
                        if (failureLogged.compareAndSet(true, false)) {
                            LOGGER.info("Nostr relay connected again: {}", url);
                        } else {
                            LOGGER.info("Nostr relay connected: {}", url);
                        }
                        reconnectScheduled.set(false);
                        sending.set(false);
                        socket = webSocket;
                        webSocket.request(1);
                        subscribe("root", NostrProtocol.rootTopic());
                        subscribe("self", NostrProtocol.selfTopic(identity.publicKey()));
                        drain();
                    });
        }

        private void subscribe(String suffix, String topic) {
            JsonObject filter = new JsonObject();
            JsonArray kinds = new JsonArray();
            kinds.add(NostrProtocol.kindForTopic(topic));
            filter.add("kinds", kinds);
            JsonArray topics = new JsonArray();
            topics.add(topic);
            filter.add("#x", topics);
            // No "since" filter on purpose: it compares event times against
            // THIS machine's clock. A client whose clock runs ahead (unsynced
            // laptop time) puts every real announcement before the window and
            // relays filter them all out. The limit below + entry TTL cope.
            filter.addProperty("limit", 100);
            JsonArray request = new JsonArray();
            request.add("REQ");
            request.add("aether-" + identity.publicKey().substring(0, 16) + "-" + suffix);
            request.add(filter);
            enqueue(request.toString());
        }

        private void publish(String json) {
            if (outbox.size() < MAX_PENDING_EVENTS) {
                enqueue(json);
            }
        }

        private void enqueue(String json) {
            outbox.add(json);
            drain();
        }

        /** Sends the next queued frame, if the socket is open and nothing is in flight. */
        private void drain() {
            WebSocket current = socket;
            if (current == null || !sending.compareAndSet(false, true)) {
                return;
            }
            String next = outbox.poll();
            if (next == null) {
                sending.set(false);
                if (!outbox.isEmpty()) {
                    drain();
                }
                return;
            }
            try {
                current.sendText(next, true).whenComplete((ignored, error) -> {
                    sending.set(false);
                    if (error != null) {
                        reportError("Nostr relay send failed: " + url);
                    }
                    drain();
                });
            } catch (RuntimeException e) {
                sending.set(false);
                reportError("Nostr relay send failed: " + url + " (" + e.getClass().getSimpleName() + ")");
            }
        }

        @Override
        public void onOpen(WebSocket webSocket) {
            // buildAsync's completion callback performs subscription and pending-event flushing.
            webSocket.request(1);
        }

        @Override
        public CompletionStage<?> onText(WebSocket webSocket, CharSequence data, boolean last) {
            synchronized (this) {
                fragmented.append(data);
                if (last) {
                    String json = fragmented.toString();
                    fragmented.setLength(0);
                    accept(json);
                }
            }
            webSocket.request(1);
            return null;
        }

        @Override
        public CompletionStage<?> onBinary(WebSocket webSocket, java.nio.ByteBuffer data, boolean last) {
            webSocket.request(1);
            return null;
        }

        @Override
        public void onError(WebSocket webSocket, Throwable error) {
            socket = null;
            if (failureLogged.compareAndSet(false, true)) {
                LOGGER.warn("Nostr relay error: {} ({})", url, rootMessage(error));
            }
            reportError("Nostr relay unavailable: " + url);
            scheduleReconnect();
        }

        @Override
        public CompletionStage<?> onClose(WebSocket webSocket, int statusCode, String reason) {
            socket = null;
            LOGGER.debug("Nostr relay closed: {} status={} {}", url, statusCode, reason);
            scheduleReconnect();
            return null;
        }

        private String diagnostics() {
            return "[" + url + " socketOpen=" + (socket != null) + " generation=" + generation
                    + " reconnectScheduled=" + reconnectScheduled.get() + " connectionClosed=" + connectionClosed
                    + " queued=" + outbox.size() + " selfSubscribedOnRelay=" + selfSubscribed.isDone() + "]";
        }

        private void scheduleReconnect() {
            if (closed || connectionClosed || !reconnectScheduled.compareAndSet(false, true)) {
                return;
            }
            scheduler.schedule(() -> {
                reconnectScheduled.set(false);
                connect();
            }, 2, TimeUnit.SECONDS);
        }

        private void close() {
            connectionClosed = true;
            generation++;
            WebSocket current = socket;
            socket = null;
            if (current != null) {
                current.sendClose(WebSocket.NORMAL_CLOSURE, "AetherPanel closed");
            }
            outbox.clear();
        }
    }

    private static String rootMessage(Throwable error) {
        Throwable cause = error;
        while (cause != null && cause.getCause() != null && cause.getCause() != cause) {
            cause = cause.getCause();
        }
        String text = cause == null ? "unknown" : cause.getClass().getSimpleName() + ": " + cause.getMessage();
        return text.length() > 160 ? text.substring(0, 160) : text;
    }

    private static final class DaemonThreadFactory implements ThreadFactory {
        @Override
        public Thread newThread(Runnable runnable) {
            Thread thread = new Thread(runnable, "aether-nostr-reconnect");
            thread.setDaemon(true);
            return thread;
        }
    }
}
