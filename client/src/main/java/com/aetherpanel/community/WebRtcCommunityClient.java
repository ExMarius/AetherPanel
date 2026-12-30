package com.aetherpanel.community;

import net.fabricmc.api.ClientModInitializer;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientLifecycleEvents;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.toast.SystemToast;
import net.minecraft.text.Text;

import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Opt-in experimental in-mod WebRTC/Nostr transport.
 * The Tailcat entry point remains available as the default and fallback flow.
 */
public final class WebRtcCommunityClient implements ClientModInitializer {
    private static final long UI_POLL_INTERVAL_MS = 2_000L;
    private static final Map<String, CommunityClientConnection> CONNECTIONS = new ConcurrentHashMap<>();

    private static MinecraftClient client;
    private static CommunityDirectory directory;
    private static volatile CommunityHost host;
    private static volatile List<CommunityServer> servers = List.of();
    private static volatile String status = "";
    private static volatile String lastError;
    private static volatile long hostGeneration;
    private static boolean hostStarting;
    private static boolean joinInFlight;
    private static boolean manualStop;
    private static long nextUiPoll;

    @Override
    public void onInitializeClient() {
        if (!WebRtcPrototypeConfig.isEnabled()) {
            return;
        }
        client = MinecraftClient.getInstance();
        // No extra buttons anywhere: panel servers are rows in vanilla Multiplayer, and
        // "Open to LAN" publishes the world over WebRTC.
        ClientTickEvents.END_CLIENT_TICK.register(WebRtcCommunityClient::tick);
        ClientLifecycleEvents.CLIENT_STOPPING.register(minecraft -> closeAll());
    }

    private static void tick(MinecraftClient minecraft) {
        long now = System.currentTimeMillis();
        if (directory != null && now >= nextUiPoll) {
            nextUiPoll = now + UI_POLL_INTERVAL_MS;
            refreshServers();
        }
        CONNECTIONS.entrySet().removeIf(entry -> entry.getValue().isClosed());
        if (host != null && minecraft.getServer() == null) {
            closeHost();
        }
        String error = lastError;
        lastError = null;
        if (error != null) {
            SystemToast.add(minecraft.getToastManager(), SystemToast.Type.PERIODIC_NOTIFICATION,
                    Text.literal("AetherPanel WebRTC (experimental)"), Text.literal(error));
        }
    }

    private static synchronized CommunityDirectory ensureDirectory() {
        if (directory != null) {
            return directory;
        }
        try {
            directory = new CommunityDirectory(
                    server -> refreshFromNetwork(),
                    WebRtcCommunityClient::routeSignal,
                    error -> {
                        status = error;
                        refreshFromNetwork();
                    });
            status = "";
        } catch (RuntimeException e) {
            status = "WebRTC discovery could not start: " + rootMessage(e);
            lastError = status;
        }
        return directory;
    }

    private static void routeSignal(NostrProtocol.Message message) {
        CommunityHost currentHost = host;
        if (currentHost != null) {
            currentHost.handleSignal(message);
        }
        for (CommunityClientConnection connection : CONNECTIONS.values()) {
            connection.handleSignal(message);
        }
    }

    private static void refreshFromNetwork() {
        refreshServers();
    }

    private static void refreshServers() {
        servers = directory == null ? List.of() : directory.entries().stream()
                .filter(server -> server.tailcatAddress() == null)
                .toList();
        PanelServers.publish(servers);
    }

    /** Starts listening for announcements. Called when the player opens the server list. */
    public static void startListening() {
        if (WebRtcPrototypeConfig.isEnabled()) {
            ensureDirectory();
        }
    }

    /** Servers currently announced to this client, without Tailcat addresses. */
    public static List<CommunityServer> listedServers() {
        return servers;
    }

    /**
     * Called when the player opens the world to LAN: the WebRTC host then forwards to that
     * same local port, so one "Open to LAN" also makes the world available over WebRTC.
     */
    public static void hostOpenedLan(MinecraftClient minecraft, int lanPort) {
        CommunityDirectory currentDirectory = ensureDirectory();
        if (currentDirectory == null || host != null || hostStarting || lanPort <= 0) {
            return;
        }
        final long request = ++hostGeneration;
        hostStarting = true;
        try {
            CommunityHost created = new CommunityHost(currentDirectory.identity(),
                    currentDirectory.relay(), "AetherPanel WebRTC World", lanPort, error -> {
                        status = error;
                        refreshFromNetwork();
                    });
            if (request != hostGeneration) {
                created.close();
                return;
            }
            host = created;
            hostStarting = false;
            status = "";
            created.start();
        } catch (RuntimeException e) {
            hostStarting = false;
            lastError = "Could not publish the world: " + rootMessage(e);
        }
    }

    /** Stops outgoing connections when the user leaves the experimental screen. */
    public static void stop() {
        manualStop = true;
        for (CommunityClientConnection connection : CONNECTIONS.values()) {
            connection.close();
        }
        CONNECTIONS.clear();
        synchronized (WebRtcCommunityClient.class) {
            joinInFlight = false;
        }
    }

    private static void closeAll() {
        stop();
        closeHost();
        if (directory != null) {
            directory.close();
            directory = null;
        }
    }

    private static String rootMessage(Throwable error) {
        if (error == null) {
            return "unknown error";
        }
        Throwable current = error;
        while (current.getCause() != null) {
            current = current.getCause();
        }
        return current.getMessage() == null ? current.toString() : current.getMessage();
    }
}
