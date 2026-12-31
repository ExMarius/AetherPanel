package com.aetherpanel.community;

import net.minecraft.client.MinecraftClient;
import net.minecraft.client.font.TextRenderer;
import net.minecraft.client.gui.DrawContext;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget;
import net.minecraft.client.network.ServerInfo;
import net.minecraft.text.Text;

/**
 * A row in vanilla Multiplayer for a panel server. It draws its own text: vanilla rows start
 * a ping by themselves, which would open a connection to the WebRTC address. The ping shows "—".
 */
public final class PanelServerEntry extends MultiplayerServerListWidget.ServerEntry {
    private final MultiplayerScreen screen;
    private final CommunityServer server;

    public PanelServerEntry(MultiplayerServerListWidget widget, MultiplayerScreen screen, ServerInfo info,
                     CommunityServer server) {
        widget.super(screen, info);
        this.screen = screen;
        this.server = server;
    }

    /** Double click and Enter land here; the Join button goes through the screen mixin. */
    @Override
    public void connect() {
        WebRtcCommunityClient.join(MinecraftClient.getInstance(), screen, server);
    }

    CommunityServer server() {
        return server;
    }

    @Override
    public void render(DrawContext context, int index, int y, int x, int entryWidth, int entryHeight,
                       int mouseX, int mouseY, boolean hovered, float tickDelta) {
        TextRenderer text = MinecraftClient.getInstance().textRenderer;
        context.drawText(text, Text.literal(server.name()), x + 4, y + 2, 0xFFFFFF, false);
        context.drawText(text, Text.literal(detail()), x + 4, y + 13, 0xA0A0A0, false);
        Text ping = Text.literal("ping —");
        context.drawText(text, ping, x + entryWidth - text.getWidth(ping) - 4, y + 2, 0xA0A0A0, false);
    }

    private String detail() {
        NostrProtocol.Status status = server.status();
        if (status == null) {
            return "Community server";
        }
        if (!status.online()) {
            return "Offline";
        }
        String motd = status.motd() == null ? "" : status.motd();
        String version = status.version() == null ? "" : status.version();
        StringBuilder line = new StringBuilder();
        if (!motd.isBlank()) {
            line.append(motd.length() > 60 ? motd.substring(0, 60) : motd).append("  ·  ");
        }
        if (!version.isBlank()) {
            line.append(version).append("  ·  ");
        }
        return line.append(status.players()).append('/').append(status.maxPlayers()).toString();
    }
}
