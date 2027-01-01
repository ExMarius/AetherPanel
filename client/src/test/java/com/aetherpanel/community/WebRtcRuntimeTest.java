package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import java.io.IOException;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

class WebRtcRuntimeTest {
    @Test
    void turnIsOffByDefault() throws IOException {
        // No default relay: the public demo TURN proved harmful in the
        // field (far geography, allocations dying mid-session). Direct
        // pairs and the e4mc tunnel carry joins; TURN is opt-in only.
        assertTrue(WebRtcRuntime.turnServers(null, null, null).isEmpty());
        assertEquals(null, WebRtcRuntime.effectiveTurnUrl());
    }

    @Test
    void turnCanBeDisabled() throws IOException {
        assertTrue(WebRtcRuntime.turnServers("none", null, null).isEmpty());
        assertTrue(WebRtcRuntime.turnServers(" NONE ", null, null).isEmpty());
    }

    @Test
    void customTurnNeedsAllThreeParts() throws IOException {
        var servers = WebRtcRuntime.turnServers("turn:example.com:3478", "user", "secret");
        assertEquals(1, servers.size());
        assertEquals("turn:example.com:3478", servers.get(0).urls.get(0));
        assertEquals("user", servers.get(0).username);
        assertThrows(IOException.class, () -> WebRtcRuntime.turnServers("turn:example.com:3478", null, null));
        assertThrows(IOException.class, () -> WebRtcRuntime.turnServers(null, "user", null));
    }
}
