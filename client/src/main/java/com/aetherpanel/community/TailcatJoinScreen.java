package com.aetherpanel.community;

import net.minecraft.client.gui.DrawContext;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.client.gui.widget.TextFieldWidget;
import net.minecraft.text.Text;

/** Manual Tailcat invitation entry for clients on other networks. */
public final class TailcatJoinScreen extends Screen {
    private final Screen parent;
    private TextFieldWidget invite;
    private TextFieldWidget port;
    private ButtonWidget connect;
    private Text status = Text.empty();

    public TailcatJoinScreen(Screen parent) {
        super(Text.translatable("aethercommunity.join"));
        this.parent = parent;
    }

    @Override
    protected void init() {
        invite = new TextFieldWidget(textRenderer, width / 2 - 150, height / 2 - 60, 300, 20,
                Text.translatable("aethercommunity.invite"));
        invite.setMaxLength(8192);
        invite.setPlaceholder(Text.translatable("aethercommunity.invite_hint"));
        addDrawableChild(invite);

        port = new TextFieldWidget(textRenderer, width / 2 - 50, height / 2 - 30, 100, 20,
                Text.translatable("aethercommunity.port_hint"));
        port.setMaxLength(5);
        port.setPlaceholder(Text.translatable("aethercommunity.port_hint"));
        port.setText("25565");
        addDrawableChild(port);

        connect = addDrawableChild(ButtonWidget.builder(
                        Text.translatable("aethercommunity.connect"), button -> begin())
                .dimensions(width / 2 - 102, height / 2 + 12, 100, 20).build());
        connect.active = false;
        addDrawableChild(ButtonWidget.builder(Text.translatable("gui.cancel"), button -> close())
                .dimensions(width / 2 + 2, height / 2 + 12, 100, 20).build());

        invite.setChangedListener(value -> updateConnect());
        port.setChangedListener(value -> updateConnect());
        updateConnect();
        setInitialFocus(invite);
    }

    private void updateConnect() {
        if (connect != null && invite != null && port != null) {
            connect.active = isInvitation(invite.getText()) && isPort(port.getText());
        }
    }

    private void begin() {
        if (!isInvitation(invite.getText()) || !isPort(port.getText())) {
            return;
        }
        final int serverPort;
        try {
            serverPort = Integer.parseInt(port.getText().trim());
        } catch (NumberFormatException e) {
            return;
        }
        connect.active = false;
        invite.setEditable(false);
        port.setEditable(false);
        status = Text.translatable("aethercommunity.starting");
        AetherCommunityClient.join(client, parent, invite.getText().trim(), serverPort)
                .whenComplete((ignored, error) -> {
                    if (error != null) {
                        client.execute(() -> {
                            status = Text.literal("Could not connect: " + rootMessage(error));
                            invite.setEditable(true);
                            port.setEditable(true);
                            updateConnect();
                        });
                    }
                });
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
        context.drawCenteredTextWithShadow(textRenderer, title, width / 2, height / 2 - 100, 0xffffff);
        context.drawCenteredTextWithShadow(textRenderer, status, width / 2, height / 2 + 46, 0xffaaaa);
    }

    private static boolean isInvitation(String value) {
        String trimmed = value.trim();
        return trimmed.length() >= 12 && trimmed.startsWith("tc")
                && trimmed.chars().noneMatch(ch -> Character.isWhitespace(ch));
    }

    private static boolean isPort(String value) {
        try {
            int port = Integer.parseInt(value.trim());
            return port >= 1 && port <= 65535;
        } catch (NumberFormatException e) {
            return false;
        }
    }

    private static String rootMessage(Throwable error) {
        while (error.getCause() != null) {
            error = error.getCause();
        }
        return error.getMessage() == null ? error.toString() : error.getMessage();
    }
}
