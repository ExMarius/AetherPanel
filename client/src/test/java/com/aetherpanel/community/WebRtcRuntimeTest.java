package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import java.io.IOException;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

class WebRtcRuntimeTest {
    @Test
    void turnFallsBackToThePublicDemoRelayByDefault() throws IOException {
        var servers = WebRtcRuntime.turnServers(null, null, null);
        assertEquals(1, servers.size());
        assertEquals(WebRtcRuntime.DEFAULT_TURN_URL, servers.get(0).urls.get(0));
        assertEquals(1, servers.get(0).urls.size(), "exactly one default TURN url");
        assertEquals(WebRtcRuntime.DEFAULT_TURN_URL, WebRtcRuntime.effectiveTurnUrl());
        assertEquals(WebRtcRuntime.DEFAULT_TURN_USERNAME, servers.get(0).username);
        assertEquals(WebRtcRuntime.DEFAULT_TURN_PASSWORD, servers.get(0).password);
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
