package com.aetherpanel.community;

import com.google.gson.JsonArray;
import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;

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
}
