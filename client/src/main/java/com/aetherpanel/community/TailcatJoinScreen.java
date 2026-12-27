package com.aetherpanel.community;

import net.minecraft.client.gui.DrawContext;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.client.gui.widget.TextFieldWidget;
import net.minecraft.text.Text;

/** Invitation entry screen shown from Minecraft's Multiplayer screen. */
public final class TailcatJoinScreen extends Screen {
    private final Screen parent;
    private TextFieldWidget invite;
    private ButtonWidget connect;
    private Text status = Text.empty();

    public TailcatJoinScreen(Screen parent) {
        super(Text.translatable("aethercommunity.join"));
        this.parent = parent;
    }

    @Override
    protected void init() {
        invite = new TextFieldWidget(textRenderer, width / 2 - 150, height / 2 - 22, 300, 20,
                Text.translatable("aethercommunity.invite"));
        invite.setMaxLength(8192);
        invite.setPlaceholder(Text.translatable("aethercommunity.invite_hint"));
        invite.setChangedListener(value -> connect.active = isInvitation(value));
        addDrawableChild(invite);
        connect = addDrawableChild(ButtonWidget.builder(
                        Text.translatable("aethercommunity.connect"), button -> begin())
                .dimensions(width / 2 - 102, height / 2 + 12, 100, 20).build());
        connect.active = false;
        addDrawableChild(ButtonWidget.builder(Text.translatable("gui.cancel"), button -> close())
                .dimensions(width / 2 + 2, height / 2 + 12, 100, 20).build());
        setInitialFocus(invite);
    }

    private void begin() {
        connect.active = false;
        invite.setEditable(false);
        status = Text.translatable("aethercommunity.starting");
        AetherCommunityClient.join(client, parent, invite.getText()).whenComplete((ignored, error) -> {
            if (error != null) {
                client.execute(() -> {
                    status = Text.literal("Could not connect: " + rootMessage(error));
                    invite.setEditable(true);
                    connect.active = true;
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
        context.drawCenteredTextWithShadow(textRenderer, title, width / 2, height / 2 - 58, 0xffffff);
        context.drawCenteredTextWithShadow(textRenderer, status, width / 2, height / 2 + 46, 0xffaaaa);
    }

    private static boolean isInvitation(String value) {
        String trimmed = value.trim();
        return trimmed.length() >= 12 && trimmed.startsWith("tc")
                && trimmed.chars().noneMatch(ch -> Character.isWhitespace(ch));
    }

    private static String rootMessage(Throwable error) {
        while (error.getCause() != null) {
            error = error.getCause();
        }
        return error.getMessage() == null ? error.toString() : error.getMessage();
    }
}
