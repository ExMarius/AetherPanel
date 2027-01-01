package com.aetherpanel.community;

import dev.kastle.webrtc.NativeLibrary;
import dev.kastle.webrtc.NativeSource;
import dev.kastle.webrtc.PeerConnectionFactory;
import dev.kastle.webrtc.PeerConnectionObserver;
import dev.kastle.webrtc.RTCIceServer;
import dev.kastle.webrtc.RTCPeerConnection;
import dev.kastle.webrtc.RTCConfiguration;
import dev.kastle.webrtc.Platform;

import java.io.IOException;
import java.io.InputStream;
import java.io.UncheckedIOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Optional;
import java.util.function.Supplier;

/** Owns the single JNI factory used by all in-mod WebRTC connections. */
public final class WebRtcRuntime {
    private static final String VERSION = "1.4.2";
    private static final Object LOCK = new Object();
    private static PeerConnectionFactory factory;
    private static boolean configured;

    private WebRtcRuntime() {
    }

    public static RTCPeerConnection createPeer(PeerConnectionObserver observer) throws IOException {
        synchronized (LOCK) {
            try {
                return factory().createPeerConnection(configuration(), observer);
            } catch (IOException e) {
                throw e;
            } catch (RuntimeException e) {
                throw new IOException("Cannot initialize the in-mod WebRTC runtime", e);
            }
        }
    }

    private static PeerConnectionFactory factory() throws IOException {
        synchronized (LOCK) {
            if (factory != null) {
                return factory;
            }
            if (!configured) {
                configureNative();
                configured = true;
            }
            factory = new PeerConnectionFactory();
            return factory;
        }
    }

    private static void configureNative() throws IOException {
        String classifier = Platform.current().classifier().orElseThrow(() ->
                new IOException("WebRTC is not supported on this operating system or architecture"));
        String mappedName = System.mapLibraryName(NativeLibrary.LIBRARY_NAME + "-" + classifier);
        String resource = nativeResource(mappedName, classifier);
        if (resource == null) {
            throw new IOException("The WebRTC native library for " + classifier
                    + " is missing from the mod JAR; expected /natives/" + mappedName);
        }
        final String resourceName = resource;
        Path staging = Path.of(System.getProperty("user.home"), ".aetherpanel", "webrtc-" + VERSION);
        try {
            Files.createDirectories(staging);
        } catch (IOException e) {
            throw new IOException("Cannot prepare the in-mod WebRTC native directory", e);
        }
        final Path stagingDirectory = staging;
        NativeLibrary.configure(new NativeSource() {
            @Override
            public Optional<Path> overridePath() {
                return Optional.empty();
            }

            @Override
            public Optional<Path> installedFile() {
                return Optional.empty();
            }

            @Override
            public Optional<String> installedSha256() {
                return Optional.empty();
            }

            @Override
            public Optional<Supplier<InputStream>> jarResource() {
                return Optional.of(() -> {
                    InputStream input = WebRtcRuntime.class.getResourceAsStream(resourceName);
                    if (input == null) {
                        throw new UncheckedIOException(new IOException(
                                "Missing WebRTC resource " + resourceName));
                    }
                    return input;
                });
            }

            @Override
            public Optional<Path> stagingDir() {
                return Optional.of(stagingDirectory);
            }

            @Override
            public String version() {
                return VERSION;
            }
        });
    }

    private static String nativeResource(String mappedName, String classifier) {
        String[] candidates = {
                "/natives/" + mappedName,
                "/" + mappedName,
                "/natives/" + classifier + "/" + mappedName,
                "/" + classifier + "/" + mappedName
        };
        for (String candidate : candidates) {
            if (WebRtcRuntime.class.getResource(candidate) != null) {
                return candidate;
            }
        }
        return null;
    }

    private static RTCConfiguration configuration() throws IOException {
        RTCConfiguration configuration = new RTCConfiguration();
        // STUN only discovers public addresses; it never relays traffic. Defaults to two
        // public servers. AETHER_STUN_URLS (comma separated) overrides them; "none" disables.
        for (String url : stunUrls()) {
            RTCIceServer stun = new RTCIceServer();
            stun.urls.add(url);
            configuration.iceServers.add(stun);
        }
        // TURN relay fallback for when the two networks cannot reach each other
        // directly (for example both behind restrictive NATs): without a relay
        // there, a direct path may not exist. Direct candidates are preferred;
        // the relay only carries traffic when no direct pair works.
        for (RTCIceServer turn : turnServers(
                setting("aether.turn.url", "AETHER_TURN_URL"),
                setting("aether.turn.username", "AETHER_TURN_USERNAME"),
                setting("aether.turn.password", "AETHER_TURN_PASSWORD"))) {
            configuration.iceServers.add(turn);
        }
        return configuration;
    }

    // No TURN relay by default. The public demo relay that used to be the
    // default was removed after field tests: it is geographically far from
    // the players (hundreds of ms of ping) and its allocations die
    // mid-session, taking game and voice down together. Direct pairs and
    // the e4mc tunnel carry joins; a relay is only used when the operator
    // configures one (aether.turn.url + credentials, or env equivalents).
    // Note for WebRtcPeer.addCandidateNow: relay candidates arriving from
    // the Rust bridge carry no serverUrl; with a configured TURN,
    // effectiveTurnUrl() below binds them to that allocation.

    /** The TURN url a relay candidate without a serverUrl should bind to, or null when TURN is off. */
    static String effectiveTurnUrl() {
        String url = setting("aether.turn.url", "AETHER_TURN_URL");
        if (url == null || url.isBlank() || url.equalsIgnoreCase("none")) {
            return null;
        }
        return url;
    }

    /**
     * TURN servers to offer. No relay unless the operator configured one:
     * a public demo relay proved harmful in the field (far geography =
     * hundreds of ms ping, allocations dying mid-session). The url "none"
     * (or nothing configured) means no relay. A partial custom
     * configuration is an error, never silently ignored. Relayed traffic
     * stays DTLS-encrypted end to end, so a relay operator cannot read
     * the game stream.
     */
    static java.util.List<RTCIceServer> turnServers(String url, String username, String password)
            throws IOException {
        String trimmedUrl = url == null ? "" : url.trim();
        String trimmedUser = username == null ? "" : username.trim();
        String trimmedPass = password == null ? "" : password.trim();
        java.util.List<RTCIceServer> servers = new java.util.ArrayList<>();
        if (trimmedUrl.equalsIgnoreCase("none")) {
            return servers;
        }
        if (trimmedUrl.isEmpty() && trimmedUser.isEmpty() && trimmedPass.isEmpty()) {
            return servers;
        }
        if (trimmedUrl.isEmpty() || trimmedUser.isEmpty() || trimmedPass.isEmpty()) {
            throw new IOException("A custom TURN server requires aether.turn.url, "
                    + "aether.turn.username and aether.turn.password (or their environment equivalents)");
        }
        servers.add(turnServer(trimmedUrl, trimmedUser, trimmedPass));
        return servers;
    }

    private static RTCIceServer turnServer(String url, String username, String password) {
        RTCIceServer server = new RTCIceServer();
        server.urls.add(url);
        server.username = username;
        server.password = password;
        return server;
    }

    static java.util.List<String> stunUrls() throws IOException {
        String raw = setting("aether.stun.urls", "AETHER_STUN_URLS");
        if (raw == null) {
            raw = "stun:stun.l.google.com:19302,stun:stun.cloudflare.com:3478";
        }
        java.util.List<String> urls = new java.util.ArrayList<>();
        if (raw.isBlank() || raw.equalsIgnoreCase("none")) {
            return urls;
        }
        for (String url : raw.split(",")) {
            String trimmed = url.trim();
            if (trimmed.isEmpty()) {
                continue;
            }
            if (!trimmed.startsWith("stun:") && !trimmed.startsWith("stuns:")) {
                throw new IOException("STUN URLs must start with stun: or stuns:");
            }
            if (urls.size() < 4) {
                urls.add(trimmed);
            }
        }
        return urls;
    }

    private static String setting(String property, String environment) {
        String value = System.getProperty(property);
        if (value == null || value.isBlank()) {
            value = System.getenv(environment);
        }
        return value == null ? null : value.trim();
    }
}
