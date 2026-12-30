package com.aetherpanel.community;

import net.minecraft.client.gui.DrawContext;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.text.Text;

import java.util.List;

/** Shows every discovered community server, paginated instead of truncating the list. */
public final class WebRtcCommunityServerScreen extends Screen {
    private static final int PAGE_SIZE = 6;
    // Same look as the vanilla Multiplayer rows of panel servers: name, detail line, ping "—".
    private static final int ROW_HEIGHT = 32;
    private static final int ROW_GAP = 3;
    private static final int ROW_WIDTH = 300;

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
        clearAndInit();
    }

    private int pageCount() {
        return Math.max(1, (servers.size() + PAGE_SIZE - 1) / PAGE_SIZE);
    }

    /** Pause like the screen that opened this one, unless this world is hosted over WebRTC. */
    @Override
    public boolean shouldPause() {
        if (WebRtcCommunityClient.isHosting()) {
            return false;
        }
        return parent != null && parent.shouldPause();
    }

    private int rowsTop() {
        int center = height / 2;
        return center - (client != null && client.getServer() != null ? 66 : 86);
    }

    private int rowLeft() {
        return width / 2 - ROW_WIDTH / 2;
    }

    private int rowTop(int index) {
        return rowsTop() + index * (ROW_HEIGHT + ROW_GAP);
    }

    @Override
    public boolean mouseClicked(double mouseX, double mouseY, int button) {
        if (button == 0) {
            int first = page * PAGE_SIZE;
            int last = Math.min(first + PAGE_SIZE, servers.size());
            for (int i = first; i < last; i++) {
                int top = rowTop(i - first);
                if (mouseX >= rowLeft() && mouseX < rowLeft() + ROW_WIDTH
                        && mouseY >= top && mouseY < top + ROW_HEIGHT) {
                    connect(servers.get(i));
                    return true;
                }
            }
        }
        return super.mouseClicked(mouseX, mouseY, button);
    }

    private static String detail(CommunityServer entry) {
        NostrProtocol.Status status = entry.status();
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
            line.append(motd.length() > 60 ? motd.substring(0, 60) : motd).append("  \u00b7  ");
        }
        if (!version.isBlank()) {
            line.append(version).append("  \u00b7  ");
        }
        return line.append(status.players()).append('/').append(status.maxPlayers()).toString();
    }

    private void drawRows(DrawContext context, int mouseX, int mouseY) {
        int first = page * PAGE_SIZE;
        int last = Math.min(first + PAGE_SIZE, servers.size());
        for (int i = first; i < last; i++) {
            CommunityServer entry = servers.get(i);
            int left = rowLeft();
            int top = rowTop(i - first);
            boolean hovered = mouseX >= left && mouseX < left + ROW_WIDTH
                    && mouseY >= top && mouseY < top + ROW_HEIGHT;
            context.fill(left, top, left + ROW_WIDTH, top + ROW_HEIGHT, hovered ? 0x80808080 : 0x60000000);
            context.drawText(textRenderer, Text.literal(entry.name()), left + 4, top + 4, 0xFFFFFF, false);
            context.drawText(textRenderer, Text.literal(detail(entry)), left + 4, top + 16, 0xA0A0A0, false);
            Text ping = Text.literal("ping \u2014");
            context.drawText(textRenderer, ping, left + ROW_WIDTH - textRenderer.getWidth(ping) - 4,
                    top + 4, 0xA0A0A0, false);
        }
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

        // Servers are drawn as rows in render() and joined by clicking a row.
        if (pageCount() > 1) {
            int pageY = center + 70;
            ButtonWidget previous = ButtonWidget.builder(Text.literal("Previous"),
                            button -> {
                                page--;
                                clearAndInit();
                            })
                    .dimensions(width / 2 - 152, pageY, 150, 20)
                    .build();
            previous.active = page > 0;
            addDrawableChild(previous);
            ButtonWidget next = ButtonWidget.builder(Text.literal("Next"),
                            button -> {
                                page++;
                                clearAndInit();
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
        drawRows(context, mouseX, mouseY);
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
