package com.aetherpanel.community.mixin;

import com.aetherpanel.community.PanelServers;
import net.minecraft.client.gui.screen.Screen;
import org.lwjgl.glfw.GLFW;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/**
 * Shift+Up/Down moves a row by its list index, and the panel rows shift those indexes.
 * While panel rows are shown, these keys are consumed instead of moving the wrong manual server.
 */
@Mixin(targets = "net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget$ServerEntry")
abstract class ServerEntryMixin {
    @Inject(method = "keyPressed(III)Z", at = @At("HEAD"), cancellable = true)
    private void aether$noReorderNextToPanelRows(int keyCode, int scanCode, int modifiers,
                                                 CallbackInfoReturnable<Boolean> cir) {
        if (Screen.hasShiftDown() && (keyCode == GLFW.GLFW_KEY_UP || keyCode == GLFW.GLFW_KEY_DOWN)
                && PanelServers.hasEntries()) {
            cir.setReturnValue(true);
        }
    }
}
