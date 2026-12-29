package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

class WebRtcPrototypeConfigTest {
    @Test
    void isDisabledUnlessExplicitlyEnabled() {
        assertFalse(WebRtcPrototypeConfig.parseEnabled(null));
        assertFalse(WebRtcPrototypeConfig.parseEnabled(""));
        assertFalse(WebRtcPrototypeConfig.parseEnabled("false"));
        assertFalse(WebRtcPrototypeConfig.parseEnabled("yes"));
    }

    @Test
    void acceptsTrueAndOne() {
        assertTrue(WebRtcPrototypeConfig.parseEnabled("true"));
        assertTrue(WebRtcPrototypeConfig.parseEnabled(" TRUE "));
        assertTrue(WebRtcPrototypeConfig.parseEnabled("1"));
    }

    @Test
    void buildDefaultOnlyAppliesWithoutExplicitValue() {
        assertTrue(WebRtcPrototypeConfig.resolveEnabled(null, true));
        assertTrue(WebRtcPrototypeConfig.resolveEnabled("  ", true));
        assertFalse(WebRtcPrototypeConfig.resolveEnabled("false", true));
        assertFalse(WebRtcPrototypeConfig.resolveEnabled(null, false));
        assertTrue(WebRtcPrototypeConfig.resolveEnabled("true", false));
    }
}
