package com.aetherpanel.community;

import net.fabricmc.api.ClientModInitializer;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientLifecycleEvents;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents;
import net.fabricmc.fabric.api.client.screen.v1.ScreenEvents;
import net.fabricmc.fabric.api.client.screen.v1.Screens;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.gui.screen.GameMenuScreen;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.screen.multiplayer.ConnectScreen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.client.network.ServerAddress;
import net.minecraft.client.network.ServerInfo;
import net.minecraft.client.toast.SystemToast;
import net.minecraft.server.integrated.IntegratedServer;
import net.minecraft.text.Text;

import java.io.IOException;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.TimeUnit;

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
        // Do not open public relay connections until the opt-in screen is used.
        ScreenEvents.AFTER_INIT.register((minecraft, screen, width, height) -> {
            if (screen instanceof MultiplayerScreen multiplayer) {
                addConnectButton(minecraft, multiplayer, width, height);
            } else if (screen instanceof GameMenuScreen gameMenu && minecraft.getServer() != null) {
                addGameMenuButton(minecraft, gameMenu, width, height);
            }
        });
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
        MinecraftClient minecraft = client;
        if (minecraft != null) {
            minecraft.execute(() -> refreshCommunityScreen(minecraft));
        }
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

    /** Connects to a listed server by its WebRTC address; returns false when the address is not one. */
    public static boolean joinListed(MinecraftClient minecraft, Screen parent, String address) {
        if (!WebRtcAddress.isValid(address)) {
            return false;
        }
        for (CommunityServer server : servers) {
            if (WebRtcAddress.of(server).equals(address)) {
                join(minecraft, parent, server);
                return true;
            }
        }
        lastError = "That server is no longer listed.";
        refreshFromNetwork();
        return true;
    }

    /** Opens the automatically discovered WebRTC server list when explicitly enabled. */
    public static void openCommunityServers(MinecraftClient minecraft, Screen parent) {
        manualStop = false;
        ensureDirectory();
        refreshServers();
        minecraft.setScreen(new WebRtcCommunityServerScreen(parent, servers,
                Text.literal(communityStatus())));
    }

    /** Called by the experimental screen so new entries appear without a manual refresh. */
    public static void refreshCommunityScreen(MinecraftClient minecraft) {
        AetherCommunityClient.refreshCommunityScreen(minecraft);
        if (minecraft.currentScreen instanceof WebRtcCommunityServerScreen screen) {
            screen.update(servers, Text.literal(communityStatus()));
        }
    }

    private static String communityStatus() {
        if (!status.isBlank()) {
            return status;
        }
        if (host != null) {
            return "Hosting your world through the experimental WebRTC transport.";
        }
        if (directory == null) {
            return "WebRTC discovery is not started.";
        }
        return servers.isEmpty() ? "Discovering community servers..." : "";
    }

    /** Connects to one discovered server without a Tailcat invitation code. */
    public static void join(MinecraftClient minecraft, Screen parent, CommunityServer server) {
        CommunityDirectory currentDirectory = ensureDirectory();
        if (server == null || currentDirectory == null) {
            return;
        }
        final CommunityClientConnection connection;
        final String key = server.hostKey() + ":" + server.id();
        synchronized (WebRtcCommunityClient.class) {
            if (joinInFlight || CONNECTIONS.containsKey(key)) {
                return;
            }
            manualStop = false;
            joinInFlight = true;
            try {
                connection = new CommunityClientConnection(currentDirectory.identity(),
                        currentDirectory.relay(), server, error -> {
                            lastError = rootMessage(error);
                            refreshFromNetwork();
                        });
                CONNECTIONS.put(key, connection);
            } catch (IOException | RuntimeException e) {
                joinInFlight = false;
                lastError = "Could not connect to the community server: " + rootMessage(e);
                return;
            }
        }

        connection.ready().orTimeout(30, TimeUnit.SECONDS).whenComplete((port, error) -> {
            synchronized (WebRtcCommunityClient.class) {
                joinInFlight = false;
            }
            if (error != null) {
                CONNECTIONS.remove(key, connection);
                connection.close();
                lastError = "Could not connect to " + server.name() + ": " + rootMessage(error);
                refreshFromNetwork();
                return;
            }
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

    /** Opens the current integrated world to experimental WebRTC players. */
    public static void hostCurrentWorld(MinecraftClient minecraft) {
        IntegratedServer server = minecraft.getServer();
        CommunityDirectory currentDirectory = ensureDirectory();
        if (server == null) {
            lastError = "Open a single-player world before hosting it through WebRTC.";
            return;
        }
        if (currentDirectory == null || host != null || hostStarting) {
            return;
        }
        final long request = ++hostGeneration;
        hostStarting = true;
        server.execute(() -> {
            if (request != hostGeneration || !hostStarting) {
                return;
            }
            CommunityWorldListener worldListener = null;
            try {
                // Bind only to loopback. Unlike openToLan, this does not start a
                // LAN announcement or expose the integrated world on the LAN.
                worldListener = new CommunityWorldListener(server, 0);
                int port = worldListener.port();
                CommunityHost created = new CommunityHost(currentDirectory.identity(),
                        currentDirectory.relay(), "AetherPanel WebRTC World", port, error -> {
                            status = error;
                            refreshFromNetwork();
                        }, worldListener);
                minecraft.execute(() -> {
                    if (request != hostGeneration) {
                        created.close();
                        return;
                    }
                    host = created;
                    hostStarting = false;
                    status = "";
                    // Announce only after the host is visible to the signaling router.
                    created.start();
                    refreshCommunityScreen(minecraft);
                });
            } catch (IOException | RuntimeException e) {
                if (worldListener != null) {
                    worldListener.close();
                }
                hostStarting = false;
                lastError = "Could not publish the world: " + rootMessage(e);
            }
        });
    }

    public static void stopHosting() {
        closeHost();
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

    private static void addGameMenuButton(MinecraftClient minecraft, GameMenuScreen screen,
                                          int width, int height) {
        String label = "WebRTC community (experimental)";
        if (findButtonByLabel(screen, label) != null) {
            return;
        }
        Screens.getButtons(screen).add(ButtonWidget.builder(Text.literal(label),
                        button -> openCommunityServers(minecraft, screen))
                .dimensions(width / 2 - 102, height - 28, 204, 20).build());
    }

    private static void addConnectButton(MinecraftClient minecraft, MultiplayerScreen screen,
                                         int width, int height) {
        String label = "WebRTC servers (experimental)";
        if (findButtonByLabel(screen, label) != null) {
            return;
        }
        ButtonWidget existing = findButtonByLabel(screen,
                Text.translatable("aethercommunity.join").getString());
        ButtonWidget direct = findButton(screen, "selectServer.direct");
        final int y;
        if (existing != null) {
            // The Tailcat entry point has already moved vanilla's first row up
            // by 24 px. Move that row and Tailcat up once more, then use the
            // freed row for WebRTC; vanilla's second row stays untouched.
            int tailcatY = existing.getY();
            for (var button : Screens.getButtons(screen)) {
                if (button != existing && button.getY() == tailcatY - 24) {
                    button.setY(button.getY() - 24);
                }
            }
            existing.setY(tailcatY - 24);
            y = tailcatY;
        } else if (direct != null) {
            int directY = direct.getY();
            for (var button : Screens.getButtons(screen)) {
                if (button.getY() == directY) {
                    button.setY(button.getY() - 24);
                }
            }
            y = directY;
        } else {
            y = height - 52;
        }
        Screens.getButtons(screen).add(ButtonWidget.builder(Text.literal(label),
                        button -> openCommunityServers(minecraft, screen))
                .dimensions(width / 2 - 102, y, 204, 20).build());
    }

    private static ButtonWidget findButton(Screen screen, String translationKey) {
        return findButtonByLabel(screen, Text.translatable(translationKey).getString());
    }

    private static ButtonWidget findButtonByLabel(Screen screen, String label) {
        return Screens.getButtons(screen).stream()
                .filter(ButtonWidget.class::isInstance)
                .map(ButtonWidget.class::cast)
                .filter(button -> button.getMessage().getString().equals(label))
                .findFirst().orElse(null);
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
