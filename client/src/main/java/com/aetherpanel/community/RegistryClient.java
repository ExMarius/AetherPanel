package com.aetherpanel.community;

import com.google.gson.Gson;

import java.io.IOException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;

/** HTTP client for the optional AetherPanel community registry. */
public final class RegistryClient {
    private static final Gson GSON = new Gson();

    /** One server published by a panel. */
    public record ServerEntry(String id, String name, String address, int port, NostrProtocol.Status status) {
        public ServerEntry(String id, String name, String address, int port) {
            this(id, name, address, port, null);
        }
    }

    private final HttpClient client = HttpClient.newBuilder()
            .connectTimeout(Duration.ofSeconds(10))
            .followRedirects(HttpClient.Redirect.NORMAL)
            .build();
    private final String baseUrl;

    private RegistryClient(String baseUrl) {
        this.baseUrl = baseUrl;
    }

    public static Optional<RegistryClient> fromEnvironment() {
        String value = System.getProperty("aether.registry.url");
        if (value == null || value.isBlank()) {
            value = System.getenv("AETHER_REGISTRY_URL");
        }
        if (value == null || value.isBlank()) {
            return Optional.empty();
        }
        value = value.trim().replaceAll("/+$", "");
        URI.create(value); // Fail early with a clear configuration error.
        return Optional.of(new RegistryClient(value));
    }

    /** Tailcat entries need a tc address and a port; key + session entries carry no port. */
    static boolean validAddressAndPort(String address, int port) {
        if (WebRtcAddress.isValid(address)) {
            return port == 0;
        }
        return address.startsWith("tc") && port >= 1 && port <= 65535;
    }

    public static boolean autoConnect() {
        String value = System.getProperty("aether.autoConnect");
        if (value == null || value.isBlank()) {
            value = System.getenv("AETHER_AUTO_CONNECT");
        }
        // Off by default: the player chooses the server in the list.
        return value != null && !value.isBlank() && Boolean.parseBoolean(value.trim());
    }

    public CompletableFuture<List<ServerEntry>> listAsync() {
        HttpRequest request = HttpRequest.newBuilder(URI.create(baseUrl + "/servers"))
                .timeout(Duration.ofSeconds(10))
                .header("Accept", "application/json")
                .GET()
                .build();
        return client.sendAsync(request, HttpResponse.BodyHandlers.ofString())
                .thenApply(response -> {
                    if (response.statusCode() < 200 || response.statusCode() >= 300) {
                        throw new CompletionException(new IOException(
                                "Community registry answered with HTTP " + response.statusCode()));
                    }
                    ServerEntry[] entries = GSON.fromJson(response.body(), ServerEntry[].class);
                    if (entries == null) {
                        return List.of();
                    }
                    for (ServerEntry entry : entries) {
                        if (entry == null
                                || entry.id() == null || entry.id().isBlank()
                                || entry.name() == null || entry.name().isBlank()
                                || entry.address() == null
                                || !validAddressAndPort(entry.address(), entry.port())) {
                            throw new CompletionException(new IOException("Invalid server in registry response"));
                        }
                    }
                    return List.of(entries);
                });
    }
}
