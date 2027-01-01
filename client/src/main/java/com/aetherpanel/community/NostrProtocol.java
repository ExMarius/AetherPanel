package com.aetherpanel.community;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.google.gson.JsonPrimitive;
import nostr.crypto.nip44.EncryptedPayloads;
import nostr.crypto.schnorr.Schnorr;

import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.time.Duration;
import java.time.ZonedDateTime;
import java.time.format.DateTimeFormatter;
import java.util.Base64;
import java.util.HexFormat;
import java.util.List;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Nostr events used by the community prototype.
 *
 * <p>Server announcements are public, signed events. Direct WebRTC signaling is
 * encrypted with NIP-44 using the sender's ephemeral secret key and the
 * recipient's x-only public key. In particular, no application-wide secret is
 * embedded in the mod: anybody who can read the mod can derive the old static
 * AES key and decrypt every event.</p>
 */
public final class NostrProtocol {
    public static final String APP_ID = "exmarius/aetherpanel-community-v1";
    public static final int MAX_CONTENT_BYTES = 32_768;
    private static final Gson GSON = new GsonBuilder().disableHtmlEscaping().create();
    private static final SecureRandom RANDOM = new SecureRandom();
    private static final HexFormat HEX = HexFormat.of();
    private static final Base64.Encoder BASE64_URL = Base64.getUrlEncoder().withoutPadding();
    private static final String ROOT_TOPIC = topic("aetherpanel-community-servers-v1");
    private static final Logger LOGGER = LoggerFactory.getLogger(NostrProtocol.class);
    /** Seconds this machine's clock is ahead of relay time (negative = behind). */
    private static volatile long clockOffsetSeconds;
    private static volatile long clockCheckedAtMillis;

    private NostrProtocol() {
    }

    /** An ephemeral secp256k1 identity. The secret key is never serialized. */
    public static final class Identity {
        private final byte[] secretKey;
        private final String publicKey;

        private Identity(byte[] secretKey, String publicKey) {
            this.secretKey = secretKey.clone();
            this.publicKey = publicKey;
        }

        public String publicKey() {
            return publicKey;
        }

        private byte[] secretKey() {
            return secretKey.clone();
        }
    }

    /** The subset of a Nostr event needed by the transport. */
    public record Event(String id, String pubkey, long createdAt, int kind,
                        List<List<String>> tags, String content, String sig) {
        public JsonObject toJson() {
            JsonObject object = new JsonObject();
            object.addProperty("id", id);
            object.addProperty("pubkey", pubkey);
            object.addProperty("created_at", createdAt);
            object.addProperty("kind", kind);
            object.add("tags", tagsToJson(tags));
            object.addProperty("content", content);
            object.addProperty("sig", sig);
            return object;
        }

        public String topic() {
            for (List<String> tag : tags) {
                if (tag.size() == 2 && "x".equals(tag.get(0))) {
                    return tag.get(1);
                }
            }
            return null;
        }

        public String recipient() {
            for (List<String> tag : tags) {
                if (tag.size() == 2 && "p".equals(tag.get(0))) {
                    return tag.get(1);
                }
            }
            return null;
        }
    }

    /** One discovery or WebRTC signaling message. */
    public record Message(String type, String from, String to, String session,
                          String name, Integer port, String sdpType, String sdp,
                          String candidate, String sdpMid, Integer sdpMLineIndex,
                          String serverUrl, String server, String reason,
                          Long seq, String b64, List<IceCandidate> candidates) {

        /** One ICE candidate inside a batched {@code candidates} message. */
        public record IceCandidate(String candidate, String sdpMid, Integer sdpMLineIndex,
                                   String serverUrl) {
        }
        public static Message announce(String from, String instance, String name, int port) {
            return new Message("announce", from, null, instance, name, port,
                    null, null, null, null, null, null, null, null, null, null, null);
        }

        public static Message description(String type, String from, String to, String session,
                                          String sdpType, String sdp) {
            return new Message(type, from, to, session, null, null, sdpType, sdp,
                    null, null, null, null, null, null, null, null, null);
        }

        public static Message ice(String type, String from, String to, String session,
                                  String candidate, String sdpMid, int sdpMLineIndex,
                                  String serverUrl) {
            return new Message(type, from, to, session, null, null, null, null,
                    candidate, sdpMid, sdpMLineIndex, serverUrl, null, null, null, null, null);
        }

        /**
         * Many ICE candidates in ONE event. Relays rate-limit and then ban
         * the burst of single-candidate events a trickle-ICE exchange used
         * to produce (observed in the field: "banned: too many rate-limit
         * violations", after which no signaling got through at all).
         */
        public static Message iceBatch(String from, String to, String session,
                                       List<IceCandidate> candidates) {
            return new Message("candidates", from, to, session, null, null, null, null,
                    null, null, null, null, null, null, null, null, List.copyOf(candidates));
        }

        public static Message control(String type, String from, String to, String session) {
            return new Message(type, from, to, session, null, null, null, null,
                    null, null, null, null, null, null, null, null, null);
        }

        /** One chunk of the relay-stream fallback transport (raw bytes, base64). */
        public static Message streamData(String from, String to, String session,
                                         long seq, String b64) {
            return new Message("data", from, to, session, null, null, null, null,
                    null, null, null, null, null, null, seq, b64, null);
        }

        /** Acknowledgement for the relay stream: highest contiguous seq received. */
        public static Message streamAck(String from, String to, String session, long ack) {
            return new Message("ack", from, to, session, null, null, null, null,
                    null, null, null, null, null, null, ack, null, null);
        }

        /** Copy of this message that names the public server the player wants to join. */
        public Message withServer(String serverSession) {
            return new Message(type, from, to, session, name, port, sdpType, sdp,
                    candidate, sdpMid, sdpMLineIndex, serverUrl, serverSession, reason, seq, b64,
                    candidates);
        }

        /** Copy of this message with a short machine-readable reason, used by {@code bye}. */
        public Message withReason(String value) {
            return new Message(type, from, to, session, name, port, sdpType, sdp,
                    candidate, sdpMid, sdpMLineIndex, serverUrl, server, value, seq, b64,
                    candidates);
        }

        public JsonObject toJson() {
            JsonObject object = new JsonObject();
            object.addProperty("v", 1);
            object.addProperty("type", type);
            object.addProperty("from", from);
            if (to != null) object.addProperty("to", to);
            if (session != null) object.addProperty("session", session);
            if (name != null) object.addProperty("name", name);
            if (port != null) object.addProperty("port", port);
            if (sdpType != null) object.addProperty("sdpType", sdpType);
            if (sdp != null) object.addProperty("sdp", sdp);
            if (candidate != null) object.addProperty("candidate", candidate);
            if (sdpMid != null) object.addProperty("sdpMid", sdpMid);
            if (sdpMLineIndex != null) object.addProperty("sdpMLineIndex", sdpMLineIndex);
            if (serverUrl != null) object.addProperty("serverUrl", serverUrl);
            if (server != null) object.addProperty("server", server);
            if (reason != null) object.addProperty("reason", reason);
            if (seq != null) object.addProperty("seq", seq);
            if (b64 != null) object.addProperty("b64", b64);
            if (candidates != null && !candidates.isEmpty()) {
                JsonArray batch = new JsonArray();
                for (IceCandidate entry : candidates) {
                    JsonObject item = new JsonObject();
                    if (entry.candidate() != null) item.addProperty("candidate", entry.candidate());
                    if (entry.sdpMid() != null) item.addProperty("sdpMid", entry.sdpMid());
                    if (entry.sdpMLineIndex() != null) {
                        item.addProperty("sdpMLineIndex", entry.sdpMLineIndex());
                    }
                    if (entry.serverUrl() != null) item.addProperty("serverUrl", entry.serverUrl());
                    batch.add(item);
                }
                object.add("candidates", batch);
            }
            return object;
        }

        public String toJsonString() {
            return GSON.toJson(toJson());
        }

        public static Message fromJson(String json) {
            JsonObject object = parseObject(json);
            if (object.get("v") == null || object.get("v").getAsInt() != 1
                    || !object.has("type") || !object.has("from")) {
                throw new IllegalArgumentException("Unsupported community message");
            }
            String type = requiredString(object, "type");
            if (!type.matches("announce|offer|answer|candidate|candidates|bye|ping|stream_open|stream_ok|data|ack|e4mc_open|e4mc_domain|tcp_open|tcp_endpoint|cf_endpoint")) {
                throw new IllegalArgumentException("Unknown community message type");
            }
            Message message = new Message(type, requiredString(object, "from"),
                    optionalString(object, "to"), optionalString(object, "session"),
                    optionalString(object, "name"), optionalInteger(object, "port"),
                    optionalString(object, "sdpType"), optionalString(object, "sdp"),
                    optionalString(object, "candidate"), optionalString(object, "sdpMid"),
                    optionalInteger(object, "sdpMLineIndex"), optionalString(object, "serverUrl"),
                    optionalString(object, "server"), optionalString(object, "reason"),
                    optionalLong(object, "seq"), optionalString(object, "b64"),
                    parseCandidates(object));
            message.validate();
            return message;
        }

        private static List<IceCandidate> parseCandidates(JsonObject object) {
            JsonElement value = object.get("candidates");
            if (value == null || value.isJsonNull()) {
                return null;
            }
            if (!value.isJsonArray() || value.getAsJsonArray().size() > 64) {
                throw new IllegalArgumentException("Invalid batched candidates");
            }
            List<IceCandidate> parsed = new ArrayList<>();
            for (JsonElement element : value.getAsJsonArray()) {
                JsonObject entry = element.getAsJsonObject();
                parsed.add(new IceCandidate(optionalString(entry, "candidate"),
                        optionalString(entry, "sdpMid"),
                        optionalInteger(entry, "sdpMLineIndex"),
                        optionalString(entry, "serverUrl")));
            }
            return List.copyOf(parsed);
        }

        private void validate() {
            requireKey(from, "sender");
            if (to != null) {
                requireKey(to, "recipient");
            }
            if (session != null && (session.isBlank() || session.length() > 128)) {
                throw new IllegalArgumentException("Invalid community session");
            }
            if (name != null && (name.isBlank() || name.length() > 80)) {
                throw new IllegalArgumentException("Invalid community server name");
            }
            if (port != null && (port < 1 || port > 65535)) {
                throw new IllegalArgumentException("Invalid community server port");
            }
            if (sdp != null && sdp.length() > MAX_CONTENT_BYTES) {
                throw new IllegalArgumentException("WebRTC description is too large");
            }
            if (candidate != null && candidate.length() > 4096) {
                throw new IllegalArgumentException("ICE candidate is too large");
            }
            if (candidates != null) {
                if (candidates.size() > 64) {
                    throw new IllegalArgumentException("Too many batched candidates");
                }
                for (IceCandidate entry : candidates) {
                    if (entry.candidate() == null || entry.candidate().length() > 4096) {
                        throw new IllegalArgumentException("Invalid batched candidate");
                    }
                }
            }
            if (seq != null && seq < 0) {
                throw new IllegalArgumentException("Invalid stream sequence");
            }
            if (b64 != null && b64.length() > 16384) {
                throw new IllegalArgumentException("Stream frame is too large");
            }
            if (server != null && (server.isBlank() || server.length() > 128)) {
                throw new IllegalArgumentException("Invalid community server session");
            }
            if (reason != null && reason.length() > 32) {
                throw new IllegalArgumentException("Invalid community reason");
            }
            if (sdpMLineIndex != null && (sdpMLineIndex < 0 || sdpMLineIndex > 1024)) {
                throw new IllegalArgumentException("Invalid ICE media index");
            }
        }

        private static void requireKey(String value, String label) {
            if (value == null || !value.matches("[0-9a-f]{64}")) {
                throw new IllegalArgumentException("Invalid " + label + " key");
            }
        }
    }

    public static Identity newIdentity() {
        byte[] secret = Schnorr.generatePrivateKey();
        String publicKey = HEX.formatHex(Schnorr.genPubKey(secret));
        return new Identity(secret, publicKey);
    }

    /** Test/support constructor for a known 32-byte secp256k1 secret. */
    static Identity fromSecret(byte[] secret) {
        if (secret == null || secret.length != 32) {
            throw new IllegalArgumentException("A Nostr secret key must contain 32 bytes");
        }
        return new Identity(secret, HEX.formatHex(Schnorr.genPubKey(secret)));
    }

    public static String rootTopic() {
        return ROOT_TOPIC;
    }

    public static String selfTopic(String publicKey) {
        requirePublicKey(publicKey);
        // Keep relay tags printable. Control characters such as NUL are escaped
        // differently by some Nostr implementations, which invalidates event IDs.
        return topic("aetherpanel-self-v1:" + publicKey);
    }

    public static String newSession() {
        byte[] bytes = new byte[16];
        RANDOM.nextBytes(bytes);
        return HEX.formatHex(bytes);
    }

    public static int kindForTopic(String topic) {
        if (topic == null) {
            throw new IllegalArgumentException("Missing Nostr topic");
        }
        int hash = 0x811c9dc5;
        for (int i = 0; i < topic.length(); i++) {
            hash = (hash ^ topic.charAt(i)) * 0x01000193;
        }
        // 30000..40000 (parameterized replaceable) is stored by relays;
        // the ephemeral 20000..30000 range is dropped/not stored by many.
        // Must match kind_for_topic in the panel (src/nostr_publish.rs).
        return Integer.remainderUnsigned(hash, 10_000) + 30_000;
    }

    /** Signs a public announcement. Its JSON payload is intentionally readable by relays. */
    public static Event sign(Identity identity, String topic, String plaintext) {
        if (identity == null || topic == null || plaintext == null) {
            throw new IllegalArgumentException("Missing Nostr signing input");
        }
        checkPlaintextSize(plaintext);
        // Announcements carry NIP-13 proof of work (see signEvent): large
        // relays reject writes from unknown keys without it.
        return signEvent(identity, topic, plaintext, List.of(List.of("x", topic)), 20);
    }

    /** Signs and NIP-44 encrypts a message for one recipient. */
    public static Event signDirect(Identity identity, String topic, String recipientPublicKey,
                                   String plaintext) {
        if (identity == null || topic == null || plaintext == null) {
            throw new IllegalArgumentException("Missing Nostr signing input");
        }
        requirePublicKey(recipientPublicKey);
        checkPlaintextSize(plaintext);
        try {
            byte[] conversationKey = EncryptedPayloads.getConversationKey(
                    HEX.formatHex(identity.secretKey), "02" + recipientPublicKey);
            byte[] nonce = new byte[32];
            RANDOM.nextBytes(nonce);
            String content = EncryptedPayloads.encrypt(plaintext, conversationKey, nonce);
            checkPlaintextSize(content);
            // Signaling also carries proof of work (18 bits): relays that
            // accepted PoW announcements silently dropped un-PoW'd offers
            // and ICE candidates, so joins never got an answer. 18 bits
            // keeps per-candidate mining under ~100ms.
            return signEvent(identity, topic, content,
                    List.of(List.of("x", topic), List.of("p", recipientPublicKey)), 18);
        } catch (RuntimeException e) {
            throw e;
        } catch (Exception e) {
            throw new IllegalStateException("Cannot encrypt direct community signaling", e);
        }
    }

    /** Decrypts a direct event received by this identity. */
    public static String decryptDirect(Identity identity, Event event) {
        if (identity == null || event == null || event.recipient() == null
                || !identity.publicKey().equals(event.recipient())) {
            throw new IllegalArgumentException("This event is not addressed to the local identity");
        }
        try {
            byte[] conversationKey = EncryptedPayloads.getConversationKey(
                    HEX.formatHex(identity.secretKey), "02" + event.pubkey());
            return EncryptedPayloads.decrypt(event.content(), conversationKey);
        } catch (RuntimeException e) {
            throw e;
        } catch (Exception e) {
            throw new IllegalArgumentException("Cannot decrypt direct community signaling", e);
        }
    }

    /** Server-list details an announcement carries. {@code online} is false when the local server did not answer. */
    public record Status(boolean online, int players, int maxPlayers, String motd, String version, int latencyMs) {
    }

    public static Status announcedStatus(String content) {
        try {
            JsonObject object = JsonParser.parseString(content).getAsJsonObject();
            boolean online = object.has("online") && object.get("online").getAsBoolean();
            return new Status(online, intField(object, "players"), intField(object, "max"),
                    stringField(object, "motd"), stringField(object, "version"), intField(object, "latency_ms"));
        } catch (RuntimeException e) {
            return null;
        }
    }

    private static int intField(JsonObject object, String key) {
        JsonElement value = object.get(key);
        if (value == null || !value.isJsonPrimitive() || !value.getAsJsonPrimitive().isNumber()) {
            return 0;
        }
        return Math.max(0, Math.min(value.getAsInt(), 100_000));
    }

    private static String stringField(JsonObject object, String key) {
        JsonElement value = object.get(key);
        if (value == null || !value.isJsonPrimitive() || !value.getAsJsonPrimitive().isString()) {
            return "";
        }
        String text = value.getAsString();
        return text.length() > 120 ? text.substring(0, 120) : text;
    }

    public static Event parseEvent(String json) {
        JsonObject object = parseObject(json);
        String id = requiredString(object, "id");
        String pubkey = requiredString(object, "pubkey");
        if (!object.has("created_at") || !object.has("kind")
                || !object.has("content") || !object.has("sig") || !object.has("tags")) {
            throw new IllegalArgumentException("Incomplete Nostr event");
        }
        long createdAt = object.get("created_at").getAsLong();
        int kind = object.get("kind").getAsInt();
        String content = requiredString(object, "content");
        String sig = requiredString(object, "sig");
        if (!id.matches("[0-9a-f]{64}") || !pubkey.matches("[0-9a-f]{64}")
                || !sig.matches("[0-9a-f]{128}") || createdAt < 0
                || content.getBytes(StandardCharsets.UTF_8).length > MAX_CONTENT_BYTES) {
            throw new IllegalArgumentException("Invalid Nostr event");
        }
        JsonArray tagArray = object.getAsJsonArray("tags");
        if (tagArray == null) {
            throw new IllegalArgumentException("Missing Nostr tags");
        }
        List<List<String>> tags = new ArrayList<>();
        for (JsonElement tagElement : tagArray) {
            JsonArray tag = tagElement.getAsJsonArray();
            List<String> values = new ArrayList<>();
            for (JsonElement value : tag) {
                if (!value.isJsonPrimitive() || !value.getAsJsonPrimitive().isString()) {
                    throw new IllegalArgumentException("Invalid Nostr tag");
                }
                values.add(value.getAsString());
            }
            if (values.size() > 8) {
                throw new IllegalArgumentException("Oversized Nostr tag");
            }
            tags.add(List.copyOf(values));
        }
        return new Event(id, pubkey, createdAt, kind, List.copyOf(tags), content, sig);
    }

    /** Verifies the event id, Schnorr signature, kind and topic tag. */
    public static boolean verify(Event event, String expectedTopic) {
        try {
            if (event == null || expectedTopic == null || !expectedTopic.equals(event.topic())
                    || event.kind() != kindForTopic(expectedTopic)) {
                return false;
            }
            String canonical = canonical(event.pubkey, event.createdAt, event.kind,
                    event.tags, event.content);
            byte[] id = sha256(canonical.getBytes(StandardCharsets.UTF_8));
            if (!HEX.formatHex(id).equals(event.id())) {
                return false;
            }
            return Schnorr.verify(id, HEX.parseHex(event.pubkey), HEX.parseHex(event.sig()));
        } catch (RuntimeException e) {
            return false;
        }
    }

    /**
     * Relay-corrected unix time. This machine's clock can run minutes or
     * hours off (unsynced OS time) and relays reject events whose created_at
     * is too far in the future ("invalid: created_at too late") — in the
     * field that silently killed every signaling publish from a skewed PC,
     * leaving the host with zero remote candidates and joins hanging.
     */
    public static long nowSeconds() {
        return System.currentTimeMillis() / 1000L + clockOffsetSeconds;
    }

    /**
     * Estimates the offset between this machine's clock and relay time from
     * the Date header of a plain HTTPS request to a configured relay, and
     * stores it for {@link #nowSeconds()}. Best-effort; quiet on failure.
     * Skipped when the powDifficulty override marks a test run (no network
     * in unit tests, timestamps stay on the raw system clock there).
     */
    public static void refreshClockOffset(List<String> relayUrls) {
        if (System.getProperty("aether.nostr.powDifficulty") != null || relayUrls == null) {
            return;
        }
        HttpClient client = HttpClient.newBuilder()
                .connectTimeout(Duration.ofSeconds(3))
                .build();
        for (String relay : relayUrls) {
            String https = relay.trim()
                    .replaceFirst("^wss://", "https://")
                    .replaceFirst("^ws://", "http://");
            try {
                URI parsed = URI.create(https);
                if (parsed.getHost() == null) {
                    continue;
                }
                URI uri = URI.create(parsed.getScheme() + "://" + parsed.getHost()
                        + (parsed.getPort() > 0 ? ":" + parsed.getPort() : "") + "/");
                HttpRequest request = HttpRequest.newBuilder(uri)
                        .timeout(Duration.ofSeconds(3))
                        .GET()
                        .build();
                long before = System.currentTimeMillis();
                HttpResponse<Void> response =
                        client.send(request, HttpResponse.BodyHandlers.discarding());
                long after = System.currentTimeMillis();
                String date = response.headers().firstValue("date").orElse(null);
                if (date == null) {
                    continue;
                }
                long serverMillis = ZonedDateTime.parse(date,
                        DateTimeFormatter.RFC_1123_DATE_TIME).toInstant().toEpochMilli();
                long offset = Math.round((serverMillis - (before + after) / 2.0) / 1000.0);
                if (Math.abs(offset) > 7L * 24 * 3600) {
                    continue; // Implausible reading; keep the previous offset.
                }
                long previous = clockOffsetSeconds;
                clockOffsetSeconds = offset;
                clockCheckedAtMillis = System.currentTimeMillis();
                if (Math.abs(offset) >= 2) {
                    LOGGER.info("Clock correction: this machine's clock is {}s {} relay time; "
                                    + "Nostr timestamps adjusted by {}s",
                            Math.abs(offset), offset > 0 ? "ahead of" : "behind", -offset);
                } else if (previous != 0) {
                    LOGGER.info("Clock correction cleared (offset now {}s)", offset);
                }
                return;
            } catch (Exception ignored) {
                // Try the next relay.
            }
        }
    }

    /** Whether a clock measurement is recent enough to trust without re-checking. */
    static boolean clockOffsetFresh() {
        return clockCheckedAtMillis > 0
                && System.currentTimeMillis() - clockCheckedAtMillis < 10 * 60 * 1000L;
    }

    private static Event signEvent(Identity identity, String topic, String content,
                                   List<List<String>> tags, int powDifficulty) {
        long createdAt = nowSeconds();
        int kind = kindForTopic(topic);
        // Parameterized-replaceable kinds (30000..40000) need a "d" tag to be
        // stored correctly; give each event its own address.
        List<List<String>> allTags = tags;
        if (kind >= 30_000 && kind < 40_000
                && tags.stream().noneMatch(tag -> !tag.isEmpty() && "d".equals(tag.get(0)))) {
            byte[] d = new byte[8];
            RANDOM.nextBytes(d);
            allTags = new ArrayList<>(tags);
            allTags.add(List.of("d", HEX.formatHex(d)));
        }
        // Operator/test override: -Daether.nostr.powDifficulty=0 disables
        // mining (unit tests sign many events and must stay fast).
        int effectivePow = powDifficulty;
        String powOverride = System.getProperty("aether.nostr.powDifficulty");
        if (powOverride != null) {
            try {
                effectivePow = Math.max(0, Integer.parseInt(powOverride.trim()));
            } catch (NumberFormatException ignored) {
                // Keep the coded difficulty on a malformed override.
            }
        }
        String canonical = canonical(identity.publicKey, createdAt, kind, allTags, content);
        byte[] id = sha256(canonical.getBytes(StandardCharsets.UTF_8));
        if (effectivePow > 0) {
            // NIP-13 proof of work: mine a nonce tag until the id has enough
            // leading zero bits. Must match sign_event_pow in the panel.
            String marker = "aetherMinemarker9f3b";
            List<List<String>> miningTags = new ArrayList<>(allTags);
            miningTags.add(List.of("nonce", marker, Integer.toString(effectivePow)));
            String template = canonical(identity.publicKey, createdAt, kind, miningTags, content);
            MessageDigest digest;
            try {
                digest = MessageDigest.getInstance("SHA-256");
            } catch (NoSuchAlgorithmException e) {
                throw new IllegalStateException("SHA-256 is unavailable", e);
            }
            // Mine over byte parts (head/counter/tail) instead of rebuilding
            // the whole canonical string per iteration.
            int markerAt = template.indexOf(marker);
            byte[] head = template.substring(0, markerAt).getBytes(StandardCharsets.UTF_8);
            byte[] tail = template.substring(markerAt + marker.length()).getBytes(StandardCharsets.UTF_8);
            long counter = 0;
            while (true) {
                digest.update(head);
                digest.update(Long.toString(counter).getBytes(StandardCharsets.UTF_8));
                byte[] minedId = digest.digest(tail);
                if (leadingZeroBits(minedId) >= effectivePow) {
                    id = minedId;
                    break;
                }
                counter++;
            }
            List<List<String>> finalTags = new ArrayList<>(allTags);
            finalTags.add(List.of("nonce", Long.toString(counter),
                    Integer.toString(effectivePow)));
            allTags = finalTags;
        }
        byte[] aux = new byte[32];
        RANDOM.nextBytes(aux);
        byte[] signature = Schnorr.sign(id, identity.secretKey(), aux);
        return new Event(HEX.formatHex(id), identity.publicKey, createdAt, kind, allTags,
                content, HEX.formatHex(signature));
    }

    private static int leadingZeroBits(byte[] id) {
        int bits = 0;
        for (byte value : id) {
            if (value == 0) {
                bits += 8;
            } else {
                return bits + Integer.numberOfLeadingZeros(value & 0xFF) - 24;
            }
        }
        return bits;
    }

    private static String canonical(String pubkey, long createdAt, int kind,
                                    List<List<String>> tags, String content) {
        JsonArray array = new JsonArray();
        array.add(new JsonPrimitive(0));
        array.add(new JsonPrimitive(pubkey));
        array.add(new JsonPrimitive(createdAt));
        array.add(new JsonPrimitive(kind));
        array.add(tagsToJson(tags));
        array.add(new JsonPrimitive(content));
        return GSON.toJson(array);
    }

    private static JsonArray tagsToJson(List<List<String>> tags) {
        JsonArray tagArray = new JsonArray();
        for (List<String> tag : tags) {
            JsonArray values = new JsonArray();
            for (String value : tag) {
                values.add(value);
            }
            tagArray.add(values);
        }
        return tagArray;
    }

    private static void checkPlaintextSize(String value) {
        if (value.getBytes(StandardCharsets.UTF_8).length > MAX_CONTENT_BYTES) {
            throw new IllegalArgumentException("Community event is too large");
        }
    }

    private static void requirePublicKey(String value) {
        if (value == null || !value.matches("[0-9a-f]{64}")) {
            throw new IllegalArgumentException("Invalid Nostr public key");
        }
    }

    private static JsonObject parseObject(String json) {
        try {
            return JsonParser.parseString(json).getAsJsonObject();
        } catch (RuntimeException e) {
            throw new IllegalArgumentException("Invalid JSON object", e);
        }
    }

    private static String requiredString(JsonObject object, String name) {
        JsonElement value = object.get(name);
        if (value == null || !value.isJsonPrimitive() || !value.getAsJsonPrimitive().isString()) {
            throw new IllegalArgumentException("Missing string field: " + name);
        }
        return value.getAsString();
    }

    private static String optionalString(JsonObject object, String name) {
        JsonElement value = object.get(name);
        return value == null || value.isJsonNull() ? null : requiredString(object, name);
    }

    private static Long optionalLong(JsonObject object, String name) {
        JsonElement value = object.get(name);
        if (value == null || value.isJsonNull()) {
            return null;
        }
        if (!value.isJsonPrimitive() || !value.getAsJsonPrimitive().isNumber()) {
            throw new IllegalArgumentException("Invalid number field: " + name);
        }
        return value.getAsLong();
    }

    private static Integer optionalInteger(JsonObject object, String name) {
        JsonElement value = object.get(name);
        if (value == null || value.isJsonNull()) {
            return null;
        }
        if (!value.isJsonPrimitive() || !value.getAsJsonPrimitive().isNumber()) {
            throw new IllegalArgumentException("Invalid integer field: " + name);
        }
        return value.getAsInt();
    }

    private static String topic(String value) {
        return BASE64_URL.encodeToString(sha256(value.getBytes(StandardCharsets.UTF_8)));
    }

    private static byte[] sha256(byte[] value) {
        try {
            return MessageDigest.getInstance("SHA-256").digest(value);
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException("SHA-256 is unavailable", e);
        }
    }
}
