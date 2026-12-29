package com.aetherpanel.community;

import java.io.IOException;
import java.io.InputStream;
import java.util.Properties;

/** Configuration for the opt-in WebRTC/Nostr prototype. */
public final class WebRtcPrototypeConfig {
    static final String DEFAULTS_RESOURCE = "/aetherpanel-webrtc.properties";

    private WebRtcPrototypeConfig() {
    }

    /**
     * Returns whether the WebRTC prototype is enabled. An explicit property or
     * environment variable always wins. Without one, the build-time default is
     * used: release builds default to disabled, while the manual test JAR
     * (built with -PwebrtcDefaultEnabled=true) defaults to enabled.
     */
    public static boolean isEnabled() {
        return resolveEnabled(setting("aether.webrtc.enabled", "AETHER_WEBRTC_ENABLED"),
                buildDefaultEnabled());
    }

    static boolean resolveEnabled(String explicitValue, boolean fallback) {
        if (explicitValue == null || explicitValue.isBlank()) {
            return fallback;
        }
        return parseEnabled(explicitValue);
    }

    static boolean parseEnabled(String value) {
        if (value == null) {
            return false;
        }
        String normalized = value.trim();
        return normalized.equalsIgnoreCase("true") || normalized.equals("1");
    }

    static boolean buildDefaultEnabled() {
        try (InputStream input = WebRtcPrototypeConfig.class.getResourceAsStream(DEFAULTS_RESOURCE)) {
            if (input == null) {
                return false;
            }
            Properties properties = new Properties();
            properties.load(input);
            return parseEnabled(properties.getProperty("webrtc.default-enabled"));
        } catch (IOException e) {
            return false;
        }
    }

    private static String setting(String property, String environment) {
        String value = System.getProperty(property);
        if (value == null || value.isBlank()) {
            value = System.getenv(environment);
        }
        return value;
    }
}
