package com.aetherpanel.community;

import net.minecraft.client.gui.DrawContext;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.text.Text;

import java.util.List;

/** Shows discovered servers and offers manual Tailcat invitation join. */
public final class CommunityServerScreen extends Screen {
    private static final int MAX_VISIBLE_SERVERS = 6;
    /** Button height plus the line of details under it. */
    private static final int ROW_HEIGHT = 36;

    private final Screen parent;
    private List<RegistryClient.ServerEntry> servers;
    private Text status;
    private boolean showEmptyMessage;
    private long connectingUntil;
    private String connectingLabel = "";

    public CommunityServerScreen(Screen parent, List<RegistryClient.ServerEntry> servers, Text status) {
        super(Text.literal("AetherPanel Community"));
        this.parent = parent;
        this.servers = List.copyOf(servers);
        this.showEmptyMessage = status == null || status.getString().isBlank();
        this.status = status == null ? Text.empty() : status;
    }

    public void update(List<RegistryClient.ServerEntry> newServers, Text newStatus) {
        if (System.currentTimeMillis() < connectingUntil) {
            newStatus = Text.literal(connectingLabel);
        }
        String newStatusText = newStatus == null ? "" : newStatus.getString();
        if (servers.equals(newServers) && status.getString().equals(newStatusText)) {
            return;
        }
        this.servers = List.copyOf(newServers);
        this.status = newStatus == null ? Text.empty() : newStatus;
        this.showEmptyMessage = this.status.getString().isBlank();
        clearAndInit();
    }

    @Override
    public void tick() {
        AetherCommunityClient.refreshCommunityScreen(client);
    }

    @Override
    protected void init() {
        int y = height / 2 - 80;
        int count = Math.min(servers.size(), MAX_VISIBLE_SERVERS);
        for (int i = 0; i < count; i++) {
            RegistryClient.ServerEntry entry = servers.get(i);
            addDrawableChild(ButtonWidget.builder(
                            Text.literal(buttonLabel(entry)), button -> connect(entry))
                    .dimensions(width / 2 - 150, y, 300, 20)
                    .build());
            y += ROW_HEIGHT;
        }

        int bottom = height / 2 + 100;
        addDrawableChild(ButtonWidget.builder(
                        Text.literal("Refresh"), button ->
                                AetherCommunityClient.openCommunityServers(client, parent))
                .dimensions(width / 2 - 220, bottom, 120, 20)
                .build());
        addDrawableChild(ButtonWidget.builder(Text.translatable("aethercommunity.join_with_code"),
                        button -> client.setScreen(new TailcatJoinScreen(CommunityServerScreen.this)))
                .dimensions(width / 2 - 90, bottom, 180, 20)
                .build());
        addDrawableChild(ButtonWidget.builder(Text.translatable("gui.cancel"), button -> close())
                .dimensions(width / 2 + 100, bottom, 120, 20)
                .build());
        // The vanilla server list (saved servers, direct connect) lives here too.
        addDrawableChild(ButtonWidget.builder(Text.literal("Saved servers"),
                        button -> client.setScreen(new MultiplayerScreen(CommunityServerScreen.this)))
                .dimensions(width / 2 - 150, bottom + 24, 300, 20)
                .build());
    }

    private static String buttonLabel(RegistryClient.ServerEntry entry) {
        NostrProtocol.Status status = entry.status();
        if (status == null || !status.online()) {
            return entry.name();
        }
        return entry.name() + "  " + status.players() + "/" + status.maxPlayers();
    }

    /** Second line under each button: MOTD, version and the server's status round-trip. */
    private static String detailsLine(RegistryClient.ServerEntry entry) {
        NostrProtocol.Status status = entry.status();
        if (status == null) {
            return "Community server";
        }
        if (!status.online()) {
            return "Offline";
        }
        StringBuilder line = new StringBuilder();
        if (!status.motd().isBlank()) {
            line.append(status.motd().length() > 60 ? status.motd().substring(0, 60) : status.motd()).append("  ·  ");
        }
        if (!status.version().isBlank()) {
            line.append(status.version()).append("  ·  ");
        }
        // The ping is measured by a short connection when the player joins, not announced.
        line.append("ping —");
        return line.toString();
    }

    private void connect(RegistryClient.ServerEntry entry) {
        // Show progress here; a failed connection returns to this list.
        connectingLabel = "Connecting to " + entry.name() + "...";
        connectingUntil = System.currentTimeMillis() + 25_000;
        status = Text.literal(connectingLabel);
        AetherCommunityClient.join(client, this, entry.address(), entry.port());
    }

    @Override
    public void close() {
        AetherCommunityClient.stop();
        client.setScreen(parent);
    }

    @Override
    public void render(DrawContext context, int mouseX, int mouseY, float delta) {
        renderBackground(context, mouseX, mouseY, delta);
        super.render(context, mouseX, mouseY, delta);
        context.drawCenteredTextWithShadow(textRenderer, title, width / 2, height / 2 - 110, 0xffffff);
        int count = Math.min(servers.size(), MAX_VISIBLE_SERVERS);
        int y = height / 2 - 80;
        for (int i = 0; i < count; i++) {
            context.drawCenteredTextWithShadow(textRenderer, Text.literal(detailsLine(servers.get(i))),
                    width / 2, y + 23, 0xaaaaaa);
            y += ROW_HEIGHT;
        }
        context.drawCenteredTextWithShadow(textRenderer, status, width / 2, height / 2 + 55, 0xffaaaa);
        if (servers.isEmpty() && showEmptyMessage) {
            context.drawCenteredTextWithShadow(
                    textRenderer, Text.literal("No online community servers found."),
                    width / 2, height / 2 + 80, 0xffffff);
        } else if (servers.size() > MAX_VISIBLE_SERVERS) {
            context.drawCenteredTextWithShadow(
                    textRenderer, Text.literal("Showing the first " + MAX_VISIBLE_SERVERS + " servers."),
                    width / 2, height / 2 + 80, 0xffffff);
        }
    }
}
