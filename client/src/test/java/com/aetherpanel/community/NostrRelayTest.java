package com.aetherpanel.community;

import com.google.gson.JsonArray;

import java.util.List;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;

class NostrRelayTest {
    @Test
    void parsesRelayEventEnvelopeAndRejectsClientEnvelope() {
        byte[] secret = new byte[32];
        secret[31] = 1;
        NostrProtocol.Identity identity = NostrProtocol.fromSecret(secret);
        NostrProtocol.Event event = NostrProtocol.sign(identity, NostrProtocol.rootTopic(), "hello");

        JsonArray relayMessage = new JsonArray();
        relayMessage.add("EVENT");
        relayMessage.add("subscription");
        relayMessage.add(event.toJson());
        NostrProtocol.Event parsed = NostrRelay.parseRelayEvent(relayMessage.toString());
        assertNotNull(parsed);
        assertEquals(event.id(), parsed.id());

        JsonArray clientMessage = new JsonArray();
        clientMessage.add("EVENT");
        clientMessage.add(event.toJson());
        assertNull(NostrRelay.parseRelayEvent(clientMessage.toString()));
    }

    @Test
    void acceptsConfiguredWebSocketRelays() {
        assertEquals(List.of("wss://relay.example.org", "ws://127.0.0.1:8080"),
                NostrRelay.parseRelayUrls("wss://relay.example.org, ws://127.0.0.1:8080"));
    }

    @Test
    void rejectsNonWebSocketRelayUrls() {
        assertThrows(IllegalArgumentException.class,
                () -> NostrRelay.parseRelayUrls("https://relay.example.org"));
        assertThrows(IllegalArgumentException.class,
                () -> NostrRelay.parseRelayUrls(",,,"));
    }
}
