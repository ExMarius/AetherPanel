package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

class NostrRelaySubscriptionTest {
    @Test
    void selfEndOfStoredEventsIsRecognised() {
        assertTrue(NostrRelay.isSelfEndOfStoredEvents("[\"EOSE\",\"aether-0123456789abcdef-self\"]"));
    }

    @Test
    void otherSubscriptionsAndEventsAreNot() {
        assertFalse(NostrRelay.isSelfEndOfStoredEvents("[\"EOSE\",\"aether-0123456789abcdef-root\"]"));
        assertFalse(NostrRelay.isSelfEndOfStoredEvents("[\"NOTICE\",\"self\"]"));
        assertFalse(NostrRelay.isSelfEndOfStoredEvents("[\"EVENT\",\"aether-x-self\",{}]"));
        assertFalse(NostrRelay.isSelfEndOfStoredEvents("not json"));
        assertFalse(NostrRelay.isSelfEndOfStoredEvents(null));
    }
}
