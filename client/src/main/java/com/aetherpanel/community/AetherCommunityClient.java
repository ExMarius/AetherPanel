package com.aetherpanel.community;

import net.fabricmc.api.ClientModInitializer;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientLifecycleEvents;
import net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents;
import net.fabricmc.fabric.api.client.screen.v1.ScreenEvents;
import net.fabricmc.fabric.api.client.screen.v1.Screens;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.screen.multiplayer.ConnectScreen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.client.network.ServerAddress;
import net.minecraft.client.network.ServerInfo;
import net.minecraft.client.toast.SystemToast;
import net.minecraft.text.Text;

import java.io.IOException;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;

/** Fabric entry point for joining an AetherPanel community server. */
public final class AetherCommunityClient implements ClientModInitializer {
    private static final long REGISTRY_POLL_INTERVAL_MS = 15_000L;

    private static TailcatProcess process;
    private static volatile String lastError;
    private static volatile String lastAddress;
    private static boolean registryPollInFlight;
    private static boolean manualStop;
    private static long nextRegistryPoll;

    @Override
    public void onInitializeClient() {
        ScreenEvents.AFTER_INIT.register((client, screen, width, height) -> {
            if (screen instanceof MultiplayerScreen multiplayer) {
                nextRegistryPoll = 0;
                addConnectButton(client, multiplayer, width);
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
        ClientLifecycleEvents.CLIENT_STOPPING.register(client -> stop());
    }

    public static CompletableFuture<Void> join(MinecraftClient client, Screen parent, String invitation) {
        final TailcatProcess started;
        synchronized (AetherCommunityClient.class) {
            manualStop = false;
            lastAddress = invitation;
            stopLocked();
            try {
                started = TailcatProcess.start(invitation);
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

    /** Opens the registry-backed server list, or the original invite screen. */
    public static void openCommunityServers(MinecraftClient client, Screen parent) {
        final Optional<RegistryClient> registry;
        try {
            registry = RegistryClient.fromEnvironment();
        } catch (RuntimeException e) {
            lastError = "Invalid community registry URL: " + rootMessage(e);
            return;
        }
        if (registry.isEmpty()) {
            client.setScreen(new TailcatJoinScreen(parent));
            return;
        }

        client.setScreen(new CommunityServerScreen(parent, List.of(),
                Text.literal("Loading community servers...")));
        registry.get().listAsync().whenComplete((servers, error) -> client.execute(() -> {
            if (error != null) {
                client.setScreen(new CommunityServerScreen(parent, List.of(),
                        Text.literal("Could not load servers: " + rootMessage(error))));
            } else {
                client.setScreen(new CommunityServerScreen(parent, servers, Text.empty()));
            }
        }));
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
                lastError = "Tailcat stopped. Reconnecting on the next registry cycle.";
            }
            return;
        }
        if (client.world == null
                && !(client.currentScreen instanceof ConnectScreen)
                && !(client.currentScreen instanceof TailcatJoinScreen)
                && !(client.currentScreen instanceof CommunityServerScreen)) {
            synchronized (AetherCommunityClient.class) {
                if (process == current) {
                    process = null;
                    current.close();
                }
            }
        }
    }

    /** Polls the optional registry and reconnects when no world or manual screen is active. */
    private static void pollRegistry(MinecraftClient client) {
        long now = System.currentTimeMillis();
        if (now < nextRegistryPoll) {
            return;
        }
        nextRegistryPoll = now + REGISTRY_POLL_INTERVAL_MS;

        final Optional<RegistryClient> registry;
        try {
            registry = RegistryClient.fromEnvironment();
        } catch (RuntimeException e) {
            return;
        }
        if (registry.isEmpty() || !RegistryClient.autoConnect()) {
            return;
        }
        synchronized (AetherCommunityClient.class) {
            if (manualStop || registryPollInFlight || process != null) {
                return;
            }
            registryPollInFlight = true;
        }

        registry.get().listAsync().whenComplete((servers, error) -> {
            synchronized (AetherCommunityClient.class) {
                registryPollInFlight = false;
            }
            if (error != null || servers.isEmpty()) {
                return;
            }
            client.execute(() -> {
                synchronized (AetherCommunityClient.class) {
                    if (manualStop || process != null) {
                        return;
                    }
                }
                if (client.world == null && client.currentScreen != null
                        && !(client.currentScreen instanceof ConnectScreen)
                        && !(client.currentScreen instanceof TailcatJoinScreen)
                        && !(client.currentScreen instanceof CommunityServerScreen)) {
                    Screen parent = client.currentScreen;
                    String address = servers.stream()
                            .filter(entry -> entry.address().equals(lastAddress))
                            .findFirst()
                            .orElse(servers.get(0))
                            .address();
                    join(client, parent, address);
                }
            });
        });
    }

    private static void addConnectButton(MinecraftClient client, MultiplayerScreen screen, int width) {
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
                        button -> {
                            if (RegistryClient.fromEnvironment().isPresent()) {
                                openCommunityServers(client, screen);
                            } else {
                                client.setScreen(new TailcatJoinScreen(screen));
                            }
                        })
                .dimensions(width / 2 - 102, firstRowY, 204, 20).build());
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
