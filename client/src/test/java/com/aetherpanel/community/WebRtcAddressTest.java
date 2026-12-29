package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

class WebRtcAddressTest {
    private static final String KEY = "a".repeat(64);

    @Test
    void addressCarriesKeyAndSessionOnly() {
        CommunityServer server = new CommunityServer("9f8e7d6c5b4a3210", "Test", KEY, 0, 1L);
        String address = WebRtcAddress.of(server);
        assertEquals("webrtc:" + KEY + "/9f8e7d6c5b4a3210", address);
        assertTrue(WebRtcAddress.isValid(address));
        assertFalse(address.contains("127.0.0.1"));
    }

    @Test
    void rejectsOtherForms() {
        assertFalse(WebRtcAddress.isValid(null));
        assertFalse(WebRtcAddress.isValid("tc" + "a".repeat(20)));
        assertFalse(WebRtcAddress.isValid("webrtc:" + "a".repeat(63) + "/s1"));
        assertFalse(WebRtcAddress.isValid("webrtc:" + KEY + "/"));
        assertFalse(WebRtcAddress.isValid("webrtc:" + KEY + "/x/../y"));
        assertFalse(WebRtcAddress.isValid("webrtc:" + KEY + "/s1 1.2.3.4:25565"));
    }

    @Test
    void keyAndSessionEntriesHaveNoPortAndTailcatEntriesNeedOne() {
        String address = "webrtc:" + KEY + "/s1";
        assertTrue(RegistryClient.validAddressAndPort(address, 0));
        assertFalse(RegistryClient.validAddressAndPort(address, 25565));
        assertTrue(RegistryClient.validAddressAndPort("tcabcdefghijkl", 25565));
        assertFalse(RegistryClient.validAddressAndPort("tcabcdefghijkl", 0));
    }
}
