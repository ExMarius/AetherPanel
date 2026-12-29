package com.aetherpanel.community;

import net.fabricmc.api.ClientModInitializer;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientLifecycleEvents;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents;
import net.fabricmc.fabric.api.client.screen.v1.ScreenEvents;
import net.fabricmc.fabric.api.client.screen.v1.Screens;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.screen.multiplayer.ConnectScreen;
import net.minecraft.client.gui.screen.DisconnectedScreen;
import net.minecraft.client.gui.screen.TitleScreen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.client.network.ServerAddress;
import net.minecraft.client.network.ServerInfo;
import net.minecraft.client.toast.SystemToast;
import net.minecraft.text.Text;

import java.io.IOException;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;

/** Fabric entry point for joining an AetherPanel community server. */
public final class AetherCommunityClient implements ClientModInitializer {
    private static final org.slf4j.Logger LOGGER =
            org.slf4j.LoggerFactory.getLogger(AetherCommunityClient.class);
    private static final long REGISTRY_POLL_INTERVAL_MS = 15_000L;

    private static TailcatProcess process;
    private static LanDiscovery discovery;
    private static CommunityDirectory nostrDirectory;
    private static volatile String lastError;
    private static volatile String lastAddress;
    private static volatile List<RegistryClient.ServerEntry> sharedEntries = List.of();
    private static volatile String sharedError = "";
    private static boolean registryPollInFlight;
    private static boolean manualStop;
    private static long nextRegistryPoll;

    @Override
    public void onInitializeClient() {
        discovery = LanDiscovery.start();
        nostrDirectory = startNostrListener();
        ScreenEvents.AFTER_INIT.register((client, screen, width, height) -> {
            if (screen instanceof MultiplayerScreen multiplayer) {
                nextRegistryPoll = 0;
                addConnectButton(client, multiplayer, width);
            } else if (screen instanceof TitleScreen) {
                replaceButton(screen, "menu.multiplayer", () -> openCommunityServers(client, screen));
            } else if (screen instanceof DisconnectedScreen) {
                // "Back to server list" after a disconnect returns to our list, not the vanilla one.
                replaceButton(screen, "gui.toMultiplayer", () -> openCommunityServers(client, new TitleScreen()));
            }
        });
        ClientTickEvents.END_CLIENT_TICK.register(client -> {
            tick(client);
            String error = lastError;
            lastError = null;
            if (error != null) {
                SystemToast.add(client.getToastManager(), SystemToast.Type.PERIODIC_NOTIFICATION,
                        Text.literal("Tailcat connection failed"), Text.literal(error));
            }
        });
        ClientLifecycleEvents.CLIENT_STOPPING.register(client -> {
            stop();
            if (discovery != null) {
                discovery.close();
                discovery = null;
            }
            if (nostrDirectory != null) {
                nostrDirectory.close();
                nostrDirectory = null;
            }
        });
    }

    public static CompletableFuture<Void> join(MinecraftClient client, Screen parent, String invitation, int port) {
        if (WebRtcCommunityClient.joinListed(client, parent, invitation)) {
            return CompletableFuture.completedFuture(null);
        }
        final TailcatProcess started;
        synchronized (AetherCommunityClient.class) {
            manualStop = false;
            lastAddress = invitation;
            stopLocked();
            try {
                started = TailcatProcess.start(invitation, port);
            } catch (IOException e) {
                return CompletableFuture.failedFuture(e);
            }
            process = started;
        }

        return started.ready().orTimeout(20, TimeUnit.SECONDS)
                .thenAccept(address -> client.execute(() -> {
                    synchronized (AetherCommunityClient.class) {
                        if (process != started) {
                            return;
                        }
                    }
                    ServerInfo info = new ServerInfo("AetherPanel Community", address,
                            ServerInfo.ServerType.OTHER);
                    ConnectScreen.connect(parent, client, ServerAddress.parse(address), info, false, null);
                }))
                .whenComplete((ignored, error) -> {
                    if (error != null) {
                        synchronized (AetherCommunityClient.class) {
                            if (process == started) {
                                process = null;
                                started.close();
                            }
                        }
                        lastError = rootMessage(error);
                    }
                });
    }

    /** Opens the automatically discovered community server list. */
    public static void openCommunityServers(MinecraftClient client, Screen parent) {
        synchronized (AetherCommunityClient.class) {
            manualStop = false;
        }
        // Listening starts only when the player opens the list (opt-in, no relay connections before).
        WebRtcCommunityClient.startListening();
        client.setScreen(new CommunityServerScreen(parent, combinedEntries(),
                Text.literal(communityStatus())));
        loadSharedRegistry(client);
    }

    /** Called by the community screen so new LAN entries appear without a manual refresh. */
    public static void refreshCommunityScreen(MinecraftClient client) {
        if (client.currentScreen instanceof CommunityServerScreen screen) {
            screen.update(combinedEntries(), Text.literal(communityStatus()));
        }
    }

    private static List<RegistryClient.ServerEntry> localEntries() {
        return discovery == null ? List.of() : discovery.entries();
    }

    private static CommunityDirectory startNostrListener() {
        try {
            return new CommunityDirectory(server -> { }, message -> { },
                    error -> LOGGER.debug("Nostr community listener: {}", error));
        } catch (RuntimeException e) {
            LOGGER.warn("Nostr community listener is unavailable", e);
            return null;
        }
    }

    private static List<CommunityServer> nostrEntries() {
        return nostrDirectory == null ? List.of() : nostrDirectory.entries();
    }

    /** Live status of LAN servers, read straight from the server. Entries expire after a few seconds. */
    private record LiveStatus(NostrProtocol.Status status, long at) {
    }

    private static final Map<String, LiveStatus> liveStatus = new java.util.concurrent.ConcurrentHashMap<>();
    private static final long LIVE_STATUS_TTL_MS = 5_000;
    private static final java.util.concurrent.ExecutorService statusExecutor =
            java.util.concurrent.Executors.newSingleThreadExecutor(runnable -> {
                Thread thread = new Thread(runnable, "aethercommunity-status");
                thread.setDaemon(true);
                return thread;
            });

    private static RegistryClient.ServerEntry withLiveStatus(RegistryClient.ServerEntry entry) {
        if (entry.status() != null) {
            return entry;
        }
        String key = entry.address() + ":" + entry.port();
        LiveStatus cached = liveStatus.get(key);
        long now = System.currentTimeMillis();
        if (cached == null || now - cached.at() > LIVE_STATUS_TTL_MS) {
            // Keep the old value while the new query runs, and never start two queries for one server.
            liveStatus.put(key, new LiveStatus(cached == null ? null : cached.status(), now));
            statusExecutor.execute(() -> {
                NostrProtocol.Status status;
                try {
                    status = ServerStatusQuery.query(entry.address(), entry.port());
                } catch (java.io.IOException | RuntimeException e) {
                    // A late answer must not flip a running server to offline: keep the last good status briefly.
                    LiveStatus previous = liveStatus.get(key);
                    boolean recentlyOnline = previous != null && previous.status() != null
                            && previous.status().online()
                            && System.currentTimeMillis() - previous.at() < 20_000;
                    status = recentlyOnline ? previous.status()
                            : new NostrProtocol.Status(false, 0, 0, "", "", 0);
                }
                liveStatus.put(key, new LiveStatus(status, System.currentTimeMillis()));
            });
        }
        LiveStatus current = liveStatus.get(key);
        if (current == null || current.status() == null) {
            return entry;
        }
        return new RegistryClient.ServerEntry(entry.id(), entry.name(), entry.address(), entry.port(),
                current.status());
    }

    private static List<RegistryClient.ServerEntry> combinedEntries() {
        Map<String, RegistryClient.ServerEntry> byAddress = new LinkedHashMap<>();
        for (RegistryClient.ServerEntry entry : localEntries()) {
            byAddress.putIfAbsent(entry.address(), withLiveStatus(entry));
        }
        // Servers announced by AetherPanel are joined through Tailcat, without a code.
        for (CommunityServer server : nostrEntries()) {
            if (server.tailcatAddress() != null) {
                byAddress.putIfAbsent(server.tailcatAddress(), new RegistryClient.ServerEntry(
                        server.id(), server.name(), server.tailcatAddress(), server.port(), server.status()));
            }
        }
        // Servers announced over WebRTC: key + session address, no port, no IP shown.
        for (CommunityServer server : WebRtcCommunityClient.listedServers()) {
            String address = WebRtcAddress.of(server);
            byAddress.putIfAbsent(address, new RegistryClient.ServerEntry(
                    server.id(), server.name(), address, 0, server.status()));
        }
        for (RegistryClient.ServerEntry entry : sharedEntries) {
            byAddress.putIfAbsent(entry.address(), entry);
        }
        return List.copyOf(byAddress.values());
    }

    private static String communityStatus() {
        if (!sharedError.isEmpty()) {
            return sharedError;
        }
        return combinedEntries().isEmpty() ? "Discovering community servers..." : "";
    }

    private static void loadSharedRegistry(MinecraftClient client) {
        final Optional<RegistryClient> registry;
        try {
            registry = RegistryClient.fromEnvironment();
        } catch (RuntimeException e) {
            sharedError = "Invalid shared registry URL: " + rootMessage(e);
            client.execute(() -> refreshCommunityScreen(client));
            return;
        }
        if (registry.isEmpty()) {
            sharedEntries = List.of();
            sharedError = "";
            client.execute(() -> refreshCommunityScreen(client));
            return;
        }

        synchronized (AetherCommunityClient.class) {
            if (registryPollInFlight) {
                return;
            }
            registryPollInFlight = true;
        }
        registry.get().listAsync().whenComplete((servers, error) -> {
            synchronized (AetherCommunityClient.class) {
                registryPollInFlight = false;
            }
            if (error != null) {
                sharedError = "Could not load shared registry: " + rootMessage(error);
            } else {
                sharedEntries = servers == null ? List.of() : List.copyOf(servers);
                sharedError = "";
            }
            client.execute(() -> {
                refreshCommunityScreen(client);
                autoConnect(client, combinedEntries());
            });
        });
    }

    public static synchronized void stop() {
        manualStop = true;
        stopLocked();
    }

    private static void stopLocked() {
        if (process != null) {
            TailcatProcess stopped = process;
            process = null;
            stopped.close();
        }
    }

    private static void tick(MinecraftClient client) {
        pollRegistry(client);

        final TailcatProcess current;
        synchronized (AetherCommunityClient.class) {
            current = process;
        }
        if (current == null) {
            return;
        }
        if (!current.isAlive()) {
            boolean unexpected;
            synchronized (AetherCommunityClient.class) {
                unexpected = process == current;
                if (unexpected) {
                    process = null;
                    current.close();
                }
            }
            if (unexpected) {
                lastError = "Tailcat stopped. Reconnecting on the next community cycle.";
            }
            return;
        }
        if (client.world == null
                && !(client.currentScreen instanceof ConnectScreen)
                && !(client.currentScreen instanceof CommunityServerScreen)
                && !(client.currentScreen instanceof TailcatJoinScreen)
                && !(client.currentScreen instanceof WebRtcCommunityServerScreen)) {
            synchronized (AetherCommunityClient.class) {
                if (process == current) {
                    process = null;
                    current.close();
                }
            }
        }
    }

    /** Polls LAN announcements and the optional shared registry for reconnection. */
    private static void pollRegistry(MinecraftClient client) {
        long now = System.currentTimeMillis();
        if (now < nextRegistryPoll) {
            return;
        }
        nextRegistryPoll = now + REGISTRY_POLL_INTERVAL_MS;
        loadSharedRegistry(client);
        autoConnect(client, combinedEntries());
    }

    private static void autoConnect(MinecraftClient client, List<RegistryClient.ServerEntry> servers) {
        if (!RegistryClient.autoConnect() || servers.isEmpty()) {
            return;
        }
        synchronized (AetherCommunityClient.class) {
            if (manualStop || process != null) {
                return;
            }
        }
        client.execute(() -> {
            synchronized (AetherCommunityClient.class) {
                if (manualStop || process != null) {
                    return;
                }
            }
            if (client.world == null && client.currentScreen != null
                    && !(client.currentScreen instanceof ConnectScreen)
                    && !(client.currentScreen instanceof CommunityServerScreen)
                    && !(client.currentScreen instanceof TailcatJoinScreen)
                    && !(client.currentScreen instanceof WebRtcCommunityServerScreen)) {
                Screen parent = client.currentScreen;
                RegistryClient.ServerEntry selected = servers.stream()
                        .filter(entry -> entry.address().equals(lastAddress))
                        .findFirst()
                        .orElse(servers.get(0));
                join(client, parent, selected.address(), selected.port());
            }
        });
    }

    private static void addConnectButton(MinecraftClient client, MultiplayerScreen screen, int width) {
        if (findButton(screen, "aethercommunity.join") != null) {
            return;
        }
        ButtonWidget direct = findButton(screen, "selectServer.direct");
        if (direct == null) {
            return;
        }
        int firstRowY = direct.getY();
        Screens.getButtons(screen).stream()
                .filter(button -> button.getY() == firstRowY)
                .forEach(button -> button.setY(button.getY() - 24));
        Screens.getButtons(screen).add(ButtonWidget.builder(
                        Text.translatable("aethercommunity.join"),
                        button -> openCommunityServers(client, screen))
                .dimensions(width / 2 - 102, firstRowY, 204, 20).build());
    }

    /** Replaces a vanilla button (found by its translation key) with one that runs {@code action}. */
    private static void replaceButton(Screen screen, String translationKey, Runnable action) {
        ButtonWidget vanilla = findButton(screen, translationKey);
        if (vanilla == null) {
            return;
        }
        Screens.getButtons(screen).remove(vanilla);
        Screens.getButtons(screen).add(ButtonWidget.builder(Text.translatable(translationKey),
                        button -> action.run())
                .dimensions(vanilla.getX(), vanilla.getY(), vanilla.getWidth(), vanilla.getHeight())
                .build());
    }

    private static ButtonWidget findButton(Screen screen, String translationKey) {
        String label = Text.translatable(translationKey).getString();
        return Screens.getButtons(screen).stream()
                .filter(ButtonWidget.class::isInstance)
                .map(ButtonWidget.class::cast)
                .filter(button -> button.getMessage().getString().equals(label))
                .findFirst().orElse(null);
    }

    private static String rootMessage(Throwable error) {
        while (error.getCause() != null) {
            error = error.getCause();
        }
        return error.getMessage() == null ? error.toString() : error.getMessage();
    }
}
