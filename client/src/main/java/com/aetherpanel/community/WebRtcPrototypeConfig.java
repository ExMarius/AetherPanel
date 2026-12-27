package com.aetherpanel.community;

/** Configuration for the opt-in WebRTC/Nostr prototype. */
public final class WebRtcPrototypeConfig {
    private WebRtcPrototypeConfig() {
    }

    /** Returns true only when the alternative prototype was explicitly enabled. */
    public static boolean isEnabled() {
        return parseEnabled(setting("aether.webrtc.enabled", "AETHER_WEBRTC_ENABLED"));
    }

    static boolean parseEnabled(String value) {
        if (value == null) {
            return false;
        }
        String normalized = value.trim();
        return normalized.equalsIgnoreCase("true") || normalized.equals("1");
    }

    private static String setting(String property, String environment) {
        String value = System.getProperty(property);
        if (value == null || value.isBlank()) {
            value = System.getenv(environment);
        }
        return value;
    }
}
