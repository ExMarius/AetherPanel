package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;

class LanDiscoveryTest {
    @Test
    void parsesAutomaticLanAnnouncement() {
        LanDiscovery.DiscoveryMessage message = LanDiscovery.parse(
                "{\"panel\":\"panel-1\",\"action\":\"put\",\"entry\":{"
                        + "\"id\":\"abc123\",\"name\":\"Survival\","
                        + "\"address\":\"tcABCDEFGHIJKLMNOP\",\"port\":25566}}");

        assertEquals("panel-1", message.panel);
        assertEquals("put", message.action);
        assertEquals("abc123", message.entry.id());
        assertEquals("Survival", message.entry.name());
        assertEquals("tcABCDEFGHIJKLMNOP", message.entry.address());
        assertEquals(25566, message.entry.port());
    }
}
