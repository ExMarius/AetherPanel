package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import java.io.IOException;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.Base64;

class WebRtcRuntimeTest {
    @Test
    void turnFallsBackToThePublicDemoRelaysByDefault() throws IOException {
        var servers = WebRtcRuntime.turnServers(null, null, null);
        assertEquals(3, servers.size());
        assertEquals(WebRtcRuntime.DEMO_METERED_TURN_URL, servers.get(0).urls.get(0));
        assertEquals(WebRtcRuntime.DEMO_METERED_TLS_TURN_URL, servers.get(1).urls.get(0));
        // One minted HMAC credential pair shared by both Metered transports.
        assertEquals(servers.get(0).username, servers.get(1).username);
        assertTrue(servers.get(0).username.endsWith(":aetherpanel"));
        assertEquals(servers.get(0).password, servers.get(1).password);
        assertEquals(20, Base64.getDecoder().decode(servers.get(0).password).length,
                "HMAC-SHA1 output is 20 bytes");
        assertEquals(WebRtcRuntime.DEMO_FREETURN_TURN_URL, servers.get(2).urls.get(0));
        assertEquals("free", servers.get(2).username);
        assertEquals("free", servers.get(2).password);
        // Several demo relays: no single url to bind serverUrl-less candidates to.
        assertNull(WebRtcRuntime.effectiveTurnUrl());
    }

    @Test
    void hmacSha1MatchesRfc2202() {
        // RFC 2202 test case 2: key "Jefe".
        assertEquals("7/zfauXrL6LSdBbV8YTfnCWafHk=",
                WebRtcRuntime.hmacSha1Base64("Jefe", "what do ya want for nothing?"));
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
