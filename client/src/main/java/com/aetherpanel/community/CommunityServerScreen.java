package com.aetherpanel.community;

import net.minecraft.client.gui.DrawContext;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.text.Text;

import java.util.List;

/** Shows servers published by AetherPanel panels instead of invitation codes. */
public final class CommunityServerScreen extends Screen {
    private static final int MAX_VISIBLE_SERVERS = 6;

    private final Screen parent;
    private final List<RegistryClient.ServerEntry> servers;
    private final Text status;
    private final boolean showEmptyMessage;

    public CommunityServerScreen(Screen parent, List<RegistryClient.ServerEntry> servers, Text status) {
        super(Text.literal("AetherPanel Community"));
        this.parent = parent;
        this.servers = servers;
        this.showEmptyMessage = status == null || status.getString().isBlank();
        this.status = status == null ? Text.empty() : status;
    }

    @Override
    protected void init() {
        int y = height / 2 - 80;
        int count = Math.min(servers.size(), MAX_VISIBLE_SERVERS);
        for (int i = 0; i < count; i++) {
            RegistryClient.ServerEntry entry = servers.get(i);
            addDrawableChild(ButtonWidget.builder(
                            Text.literal(entry.name()), button -> connect(entry))
                    .dimensions(width / 2 - 150, y, 300, 20)
                    .build());
            y += 24;
        }

        int bottom = height / 2 + 100;
        addDrawableChild(ButtonWidget.builder(
                        Text.literal("Refresh"), button ->
                                AetherCommunityClient.openCommunityServers(client, parent))
                .dimensions(width / 2 - 152, bottom, 150, 20)
                .build());
        addDrawableChild(ButtonWidget.builder(Text.translatable("gui.cancel"), button -> close())
                .dimensions(width / 2 + 2, bottom, 150, 20)
                .build());
    }

    private void connect(RegistryClient.ServerEntry entry) {
        AetherCommunityClient.join(client, parent, entry.address(), entry.port());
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
