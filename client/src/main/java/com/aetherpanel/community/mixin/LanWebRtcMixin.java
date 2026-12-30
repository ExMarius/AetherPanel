package com.aetherpanel.community.mixin;

import com.aetherpanel.community.WebRtcCommunityClient;
import net.minecraft.client.MinecraftClient;
import net.minecraft.server.integrated.IntegratedServer;
import net.minecraft.world.GameMode;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/** "Open to LAN" also publishes the world over WebRTC, forwarding to the LAN port. */
@Mixin(IntegratedServer.class)
abstract class LanWebRtcMixin {
    @Inject(method = "openToLan(Lnet/minecraft/world/GameMode;ZI)Z", at = @At("RETURN"), require = 0)
    private void aether$publishLanOverWebRtc(GameMode gameMode, boolean cheats, int port,
                                             CallbackInfoReturnable<Boolean> cir) {
        if (Boolean.TRUE.equals(cir.getReturnValue())) {
            WebRtcCommunityClient.hostOpenedLan(MinecraftClient.getInstance(),
                    ((IntegratedServer) (Object) this).getServerPort());
        }
    }
}
