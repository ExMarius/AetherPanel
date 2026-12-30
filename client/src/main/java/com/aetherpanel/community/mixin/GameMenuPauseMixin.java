package com.aetherpanel.community.mixin;

import com.aetherpanel.community.WebRtcCommunityClient;
import net.minecraft.client.gui.screen.GameMenuScreen;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/**
 * While this world is hosted over WebRTC, the Esc menu must not pause the integrated server:
 * a paused server does not finish logins, so friends could not join while the menu was open.
 */
@Mixin(GameMenuScreen.class)
abstract class GameMenuPauseMixin {
    @Inject(method = "shouldPause()Z", at = @At("HEAD"), cancellable = true, require = 0)
    private void aether$keepHostedWorldRunning(CallbackInfoReturnable<Boolean> cir) {
        if (WebRtcCommunityClient.isHosting()) {
            cir.setReturnValue(false);
        }
    }
}
