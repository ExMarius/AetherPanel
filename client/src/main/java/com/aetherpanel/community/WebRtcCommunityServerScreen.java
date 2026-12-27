package com.aetherpanel.community;

import net.minecraft.client.gui.DrawContext;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.text.Text;

import java.util.List;

/** Shows every discovered community server, paginated instead of truncating the list. */
public final class WebRtcCommunityServerScreen extends Screen {
    private static final int PAGE_SIZE = 6;

    private final Screen parent;
    private List<CommunityServer> servers;
    private Text status;
    private int page;

    public WebRtcCommunityServerScreen(Screen parent, List<CommunityServer> servers, Text status) {
        super(Text.literal("AetherPanel WebRTC (experimental)"));
        this.parent = parent;
        this.servers = List.copyOf(servers);
        this.status = status == null ? Text.empty() : status;
    }

    public void update(List<CommunityServer> newServers, Text newStatus) {
        String newStatusText = newStatus == null ? "" : newStatus.getString();
        if (servers.equals(newServers) && status.getString().equals(newStatusText)) {
            return;
        }
        this.servers = List.copyOf(newServers);
        this.status = newStatus == null ? Text.empty() : newStatus;
        this.page = Math.min(page, pageCount() - 1);
        clearChildren();
        init();
    }

    private int pageCount() {
        return Math.max(1, (servers.size() + PAGE_SIZE - 1) / PAGE_SIZE);
    }

    @Override
    public void tick() {
        WebRtcCommunityClient.refreshCommunityScreen(client);
    }

    @Override
    protected void init() {
        int center = height / 2;
        if (client != null && client.getServer() != null) {
            boolean hosting = WebRtcCommunityClient.isHosting();
            addDrawableChild(ButtonWidget.builder(
                            Text.literal(hosting ? "Stop WebRTC hosting" : "Host current world (WebRTC)"),
                            button -> {
                                if (hosting) {
                                    WebRtcCommunityClient.stopHosting();
                                } else {
                                    WebRtcCommunityClient.hostCurrentWorld(client);
                                }
                            })
                    .dimensions(width / 2 - 150, center - 96, 300, 20)
                    .build());
        }

        int first = page * PAGE_SIZE;
        int last = Math.min(first + PAGE_SIZE, servers.size());
        int y = center - (client != null && client.getServer() != null ? 66 : 86);
        for (int i = first; i < last; i++) {
            CommunityServer entry = servers.get(i);
            addDrawableChild(ButtonWidget.builder(Text.literal(entry.name()),
                            button -> connect(entry))
                    .dimensions(width / 2 - 150, y, 300, 20)
                    .build());
            y += 23;
        }

        if (pageCount() > 1) {
            int pageY = center + 70;
            ButtonWidget previous = ButtonWidget.builder(Text.literal("Previous"),
                            button -> {
                                page--;
                                clearChildren();
                                init();
                            })
                    .dimensions(width / 2 - 152, pageY, 150, 20)
                    .build();
            previous.active = page > 0;
            addDrawableChild(previous);
            ButtonWidget next = ButtonWidget.builder(Text.literal("Next"),
                            button -> {
                                page++;
                                clearChildren();
                                init();
                            })
                    .dimensions(width / 2 + 2, pageY, 150, 20)
                    .build();
            next.active = page + 1 < pageCount();
            addDrawableChild(next);
        }

        int bottom = height - 28;
        addDrawableChild(ButtonWidget.builder(Text.literal("Refresh"), button ->
                        WebRtcCommunityClient.openCommunityServers(client, parent))
                .dimensions(width / 2 - 152, bottom, 150, 20)
                .build());
        addDrawableChild(ButtonWidget.builder(Text.translatable("gui.cancel"), button -> close())
                .dimensions(width / 2 + 2, bottom, 150, 20)
                .build());
    }

    private void connect(CommunityServer entry) {
        WebRtcCommunityClient.join(client, parent, entry);
    }

    @Override
    public void close() {
        WebRtcCommunityClient.stop();
        client.setScreen(parent);
    }

    @Override
    public void render(DrawContext context, int mouseX, int mouseY, float delta) {
        renderBackground(context, mouseX, mouseY, delta);
        super.render(context, mouseX, mouseY, delta);
        int center = height / 2;
        context.drawCenteredTextWithShadow(textRenderer, title, width / 2, center - 122, 0xffffff);
        context.drawCenteredTextWithShadow(textRenderer, status, width / 2, center + 96, 0xffaaaa);
        if (servers.isEmpty()) {
            context.drawCenteredTextWithShadow(textRenderer,
                    Text.literal("No online community servers found yet."),
                    width / 2, center + 118, 0xffffff);
        } else if (pageCount() > 1) {
            context.drawCenteredTextWithShadow(textRenderer,
                    Text.literal("Page " + (page + 1) + " of " + pageCount()),
                    width / 2, center + 118, 0xffffff);
        }
    }
}
