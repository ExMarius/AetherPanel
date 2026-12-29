package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

class NostrProtocolTest {
    @Test
    void signsPublicAnnouncementAndVerifiesIt() {
        NostrProtocol.Identity identity = identity(1);
        NostrProtocol.Message announcement = NostrProtocol.Message.announce(
                identity.publicKey(), "session-1", "World", 25565);
        NostrProtocol.Event event = NostrProtocol.sign(identity, NostrProtocol.rootTopic(),
                announcement.toJsonString());

        assertTrue(NostrProtocol.verify(event, NostrProtocol.rootTopic()));
        assertEquals(NostrProtocol.rootTopic(), event.topic());
        assertEquals(announcement, NostrProtocol.Message.fromJson(event.content()));
        assertFalse(NostrProtocol.verify(event, NostrProtocol.selfTopic(identity.publicKey())));
    }

    @Test
    void encryptsDirectSignalingForTheRecipient() {
        NostrProtocol.Identity alice = identity(1);
        NostrProtocol.Identity bob = identity(2);
        String topic = NostrProtocol.selfTopic(bob.publicKey());
        NostrProtocol.Message offer = NostrProtocol.Message.description("offer", alice.publicKey(),
                bob.publicKey(), "session-1", "offer", "v=0 test-sdp");
        NostrProtocol.Event event = NostrProtocol.signDirect(alice, topic, bob.publicKey(),
                offer.toJsonString());

        assertTrue(NostrProtocol.verify(event, topic));
        assertEquals(bob.publicKey(), event.recipient());
        assertNotEquals(offer.toJsonString(), event.content());
        assertEquals(offer, NostrProtocol.Message.fromJson(
                NostrProtocol.decryptDirect(bob, event)));
        assertThrows(IllegalArgumentException.class, () -> NostrProtocol.decryptDirect(alice, event));
    }

    @Test
    void rejectsTamperingAndWrongTopics() {
        NostrProtocol.Identity identity = identity(1);
        String topic = NostrProtocol.rootTopic();
        NostrProtocol.Event event = NostrProtocol.sign(identity, topic, "hello");

        assertFalse(NostrProtocol.verify(event, NostrProtocol.selfTopic(identity.publicKey())));
        NostrProtocol.Event tampered = new NostrProtocol.Event(event.id(), event.pubkey(),
                event.createdAt(), event.kind(), event.tags(), "different", event.sig());
        assertFalse(NostrProtocol.verify(tampered, topic));
    }

    @Test
    void derivesStableTopicsAndEphemeralKinds() {
        String first = NostrProtocol.selfTopic("00".repeat(32));
        String second = NostrProtocol.selfTopic("00".repeat(32));
        assertEquals(first, second);
        assertEquals(NostrProtocol.kindForTopic(first), NostrProtocol.kindForTopic(second));
        assertTrue(NostrProtocol.kindForTopic(first) >= 20_000);
        assertTrue(NostrProtocol.kindForTopic(first) <= 29_999);
        assertNotEquals(NostrProtocol.rootTopic(), first);
        assertTrue(first.chars().allMatch(c -> c >= 0x20 && c != 0x7f));
    }

    @Test
    void rejectsMalformedMessagesAndEvents() {
        assertThrows(IllegalArgumentException.class,
                () -> NostrProtocol.Message.fromJson("not-json"));
        assertThrows(IllegalArgumentException.class,
                () -> NostrProtocol.parseEvent("{}"));
        assertThrows(IllegalArgumentException.class,
                () -> NostrProtocol.selfTopic("not-a-key"));
    }

    @Test
    void signsRootWithdrawal() {
        NostrProtocol.Identity identity = identity(3);
        NostrProtocol.Message withdrawal = NostrProtocol.Message.control(
                "bye", identity.publicKey(), null, "session-1");
        NostrProtocol.Event event = NostrProtocol.sign(identity, NostrProtocol.rootTopic(),
                withdrawal.toJsonString());

        assertTrue(NostrProtocol.verify(event, NostrProtocol.rootTopic()));
        NostrProtocol.Message parsed = NostrProtocol.Message.fromJson(event.content());
        assertEquals("bye", parsed.type());
        assertEquals("session-1", parsed.session());
        assertNull(parsed.to());
    }

    private static NostrProtocol.Identity identity(int value) {
        byte[] secret = new byte[32];
        secret[31] = (byte) value;
        return NostrProtocol.fromSecret(secret);
    }

    @Test
    void readsOnlyWellFormedTailcatAddresses() {
        org.junit.jupiter.api.Assertions.assertEquals("tcABCDEFGHIJKLMNOP",
                NostrProtocol.announcedAddress("{\"address\":\"tcABCDEFGHIJKLMNOP\"}"));
        org.junit.jupiter.api.Assertions.assertNull(NostrProtocol.announcedAddress("{}"));
        org.junit.jupiter.api.Assertions.assertNull(NostrProtocol.announcedAddress("{\"address\":\"short\"}"));
        org.junit.jupiter.api.Assertions.assertNull(NostrProtocol.announcedAddress("{\"address\":\"http://x\"}"));
        org.junit.jupiter.api.Assertions.assertNull(NostrProtocol.announcedAddress("not json"));
    }
}
