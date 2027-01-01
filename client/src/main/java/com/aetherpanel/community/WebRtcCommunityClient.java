package com.aetherpanel.community;

import net.fabricmc.api.ClientModInitializer;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientLifecycleEvents;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.gui.screen.multiplayer.ConnectScreen;
import net.minecraft.client.network.ServerAddress;
import net.minecraft.client.network.ServerInfo;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.toast.SystemToast;
import net.minecraft.text.Text;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

import java.io.IOException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.ArrayList;
import java.util.Collections;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Opt-in experimental in-mod WebRTC/Nostr transport.
 */
public final class WebRtcCommunityClient implements ClientModInitializer {
    private static final Logger LOGGER = LoggerFactory.getLogger(WebRtcCommunityClient.class);
    private static final long UI_POLL_INTERVAL_MS = 2_000L;
    private static final Map<String, JoinConnection> CONNECTIONS = new ConcurrentHashMap<>();

    private static MinecraftClient client;
    private static CommunityDirectory directory;
    private static volatile CommunityHost host;
    private static volatile List<CommunityServer> servers = List.of();
    private static volatile String status = "";
    private static volatile String lastError;
    private static volatile long hostGeneration;
    private static boolean hostStarting;
    private static boolean joinInFlight;
    private static JoinConnection pendingJoin;
    private static String pendingJoinKey;
    /** Attempts cancelled by a newer Join click; their completion stays quiet. */
    private static final Set<JoinConnection> cancelledJoins =
            Collections.newSetFromMap(new IdentityHashMap<>());
    private static boolean manualStop;
    private static long nextUiPoll;

    @Override
    public void onInitializeClient() {
        if (!WebRtcPrototypeConfig.isEnabled()) {
            // The normal release JAR ships disabled by default and used to fail
            // silently: no entry in Multiplayer and nothing in the log. Say so.
            LOGGER.warn("AetherPanel Community is DISABLED in this JAR build, so no panel "
                    + "servers will appear in Multiplayer. Use the WebRTC test JAR, or launch "
                    + "with -Daether.webrtc.enabled=true");
            return;
        }
        LOGGER.info("AetherPanel Community enabled; panel servers appear in Multiplayer "
                + "once discovery connects to the Nostr relays");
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
                    Text.literal("AetherPanel"), Text.literal(error));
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
            LOGGER.info("AetherPanel discovery started (preferIPv4Stack={}): {}",
                    System.getProperty("java.net.preferIPv4Stack"), directory.relay().diagnostics());
        } catch (RuntimeException e) {
            status = "WebRTC discovery could not start: " + rootMessage(e);
            lastError = status;
            LOGGER.warn("AetherPanel discovery could not start", e);
        }
        return directory;
    }

    private static void routeSignal(NostrProtocol.Message message) {
        CommunityHost currentHost = host;
        if (currentHost != null) {
            currentHost.handleSignal(message);
        }
        for (JoinConnection connection : CONNECTIONS.values()) {
            connection.handleSignal(message);
        }
    }

    private static void refreshFromNetwork() {
        refreshServers();
    }

    private static void refreshServers() {
        servers = directory == null ? List.of() : directory.entries().stream().toList();
        PanelServers.publish(servers);
    }

    /** Starts listening for announcements. Called when the player opens the server list. */
    public static void startListening() {
        if (WebRtcPrototypeConfig.isEnabled()) {
            ensureDirectory();
        }
    }

    /** Servers currently announced to this client. */
    public static List<CommunityServer> listedServers() {
        return servers;
    }

    /** Connects to one discovered server. */
    public static void join(MinecraftClient minecraft, Screen parent, CommunityServer server) {
        CommunityDirectory currentDirectory = ensureDirectory();
        if (server == null || currentDirectory == null) {
            lastError = "AetherPanel: server discovery is not running yet. Open Multiplayer again and retry.";
            return;
        }
        final String key = server.hostKey() + ":" + server.id();
        // Spam-proof: re-clicking Join for the server already connecting
        // must not cancel the attempt in flight (users re-click exactly
        // while negotiation is slow). Only a different server, or an
        // already-finished attempt, supersedes.
        synchronized (WebRtcCommunityClient.class) {
            if (key.equals(pendingJoinKey) && pendingJoin != null && !pendingJoin.ready().isDone()) {
                return;
            }
        }
        // A fresh click always wins: cancel any attempt still running (for this
        // or another server) instead of dead-ending on "already connecting".
        // The cancelled attempt's completion stays quiet (see cancelledJoins).
        List<JoinConnection> stale = new ArrayList<>();
        synchronized (WebRtcCommunityClient.class) {
            JoinConnection sameServer = CONNECTIONS.remove(key);
            if (sameServer != null) {
                stale.add(sameServer);
            }
            if (pendingJoin != null && pendingJoin != sameServer) {
                stale.add(pendingJoin);
            }
            if (!stale.isEmpty()) {
                for (JoinConnection old : stale) {
                    if (!old.ready().isDone()) {
                        cancelledJoins.add(old);
                    }
                }
                pendingJoin = null;
                joinInFlight = false;
            }
        }
        for (JoinConnection old : stale) {
            old.close();
        }
        // One automatic retry: a first attempt that fails quickly (a relay
        // hiccup, a stale listing, a lost race) should not cost a second
        // click. It fires only when nothing superseded this join meanwhile.
        final java.util.concurrent.atomic.AtomicInteger attempt = new java.util.concurrent.atomic.AtomicInteger();
        final long startedAt = System.currentTimeMillis();
        beginAttempt(minecraft, parent, server, currentDirectory, key, attempt, startedAt);
    }

    /**
     * Single funnel for every join failure: ready errors, fatal leg errors,
     * and post-connect teardown (a direct leg that died mid-login, reported
     * through the error listener after ready already completed). Retries up
     * to twice automatically unless the join was cancelled/superseded, stopped
     * manually, already retried, or failed for a reason retrying cannot fix
     * (host not listed / rate-limited).
     */
    private static void onJoinFailure(Throwable error, JoinConnection connection, String key,
                                      java.util.concurrent.atomic.AtomicInteger attempt, long startedAt,
                                      MinecraftClient minecraft, Screen parent, CommunityServer server,
                                      CommunityDirectory directory) {
        if (connection == null) {
            lastError = rootMessage(error);
            refreshFromNetwork();
            return;
        }
        boolean wasCancelled;
        synchronized (WebRtcCommunityClient.class) {
            wasCancelled = cancelledJoins.remove(connection);
            if (pendingJoin == connection) {
                pendingJoin = null;
                pendingJoinKey = null;
                joinInFlight = false;
            }
        }
        CONNECTIONS.remove(key, connection);
        connection.close();
        String message = rootMessage(error);
        boolean hopeless = message.contains("offline or not listed") || message.contains("too many requests");
        boolean retry = !wasCancelled && !manualStop && !hopeless && attempt.get() < 2
                && System.currentTimeMillis() - startedAt < 90_000;
        if (retry) {
            // Back off between retries: a leg that just died mid-login often
            // needs its NAT binding / TURN allocation to settle before a
            // fresh attempt stands a fair chance.
            long delayMs = attempt.get() == 0 ? 2_000 : 4_000;
            attempt.incrementAndGet();
            CompletableFuture.delayedExecutor(delayMs, TimeUnit.MILLISECONDS).execute(() -> {
                synchronized (WebRtcCommunityClient.class) {
                    if (manualStop || joinInFlight || pendingJoin != null) {
                        return;
                    }
                }
                beginAttempt(minecraft, parent, server, directory, key, attempt, startedAt);
            });
            return;
        }
        if (!wasCancelled) {
            lastError = "Could not connect to " + server.name() + ": " + message;
            refreshFromNetwork();
        }
    }

    private static void beginAttempt(MinecraftClient minecraft, Screen parent, CommunityServer server,
                                     CommunityDirectory directory, String key,
                                     java.util.concurrent.atomic.AtomicInteger attempt, long startedAt) {
        final JoinConnection connection;
        final java.util.concurrent.atomic.AtomicReference<JoinConnection> selfRef =
                new java.util.concurrent.atomic.AtomicReference<>();
        synchronized (WebRtcCommunityClient.class) {
            manualStop = false;
            joinInFlight = true;
            try {
                connection = new FallbackJoinConnection(directory.identity(),
                        directory.relay(), server, error -> onJoinFailure(error, selfRef.get(), key, attempt,
                                startedAt, minecraft, parent, server, directory));
                selfRef.set(connection);
                CONNECTIONS.put(key, connection);
                pendingJoin = connection;
                pendingJoinKey = key;
            } catch (IOException | RuntimeException e) {
                joinInFlight = false;
                lastError = "Could not connect to the community server: " + rootMessage(e);
                return;
            }
        }

        // No announcement on purpose: pressing Join should feel instant and quiet.
        // The WebRTC attempt plus the relay-stream fallback share this budget.
        connection.ready().orTimeout(90, TimeUnit.SECONDS).whenComplete((port, error) -> {
            if (error != null) {
                onJoinFailure(error, connection, key, attempt, startedAt, minecraft, parent, server, directory);
                return;
            }
            synchronized (WebRtcCommunityClient.class) {
                if (pendingJoin == connection) {
                    pendingJoin = null;
                    pendingJoinKey = null;
                    joinInFlight = false;
                }
            }
            lastError = null;
            int localPort = port;
            minecraft.execute(() -> {
                if (connection.isClosed() || manualStop) {
                    connection.close();
                    return;
                }
                ServerInfo info = new ServerInfo(server.name(), "127.0.0.1:" + localPort,
                        ServerInfo.ServerType.OTHER);
                ConnectScreen.connect(parent, minecraft,
                        ServerAddress.parse("127.0.0.1:" + localPort), info, false, null);
            });
        });
    }

    public static boolean isHosting() {
        return host != null;
    }

    private static void closeHost() {
        hostGeneration++;
        hostStarting = false;
        CommunityHost current = host;
        host = null;
        if (current != null) {
            current.close();
        }
        refreshFromNetwork();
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
        for (JoinConnection connection : CONNECTIONS.values()) {
            connection.close();
        }
        CONNECTIONS.clear();
        synchronized (WebRtcCommunityClient.class) {
            pendingJoin = null;
            cancelledJoins.clear();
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
        if (current instanceof java.util.concurrent.TimeoutException) {
            return "the host did not answer in time — make sure the host panel and this mod are both up to date (same release), then try again";
        }
        return current.getMessage() == null ? current.toString() : current.getMessage();
    }
}
