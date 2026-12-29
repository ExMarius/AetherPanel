package com.aetherpanel.community.mixin;

import com.aetherpanel.community.CommunityServer;
import com.aetherpanel.community.PanelServerEntry;
import com.aetherpanel.community.PanelServers;
import com.aetherpanel.community.WebRtcCommunityClient;
import net.minecraft.client.MinecraftClient;
import net.minecraft.client.gui.screen.Screen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget;
import net.minecraft.client.gui.widget.ButtonWidget;
import net.minecraft.client.network.ServerInfo;
import net.minecraft.client.option.ServerList;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

import java.util.Optional;

/**
 * Vanilla Multiplayer: starts discovery when the screen opens, keeps panel rows out of the
 * manual server actions, and sends Join on a panel row to WebRTC.
 */
@Mixin(MultiplayerScreen.class)
abstract class MultiplayerScreenMixin {
    @Shadow
    protected MultiplayerServerListWidget serverListWidget;

    @Shadow
    private ServerList serverList;

    @Shadow
    private ButtonWidget buttonEdit;

    @Shadow
    private ButtonWidget buttonDelete;

    @Shadow
    private ButtonWidget buttonJoin;

    @Unique
    private int aether$shownVersion;

    @Inject(method = "init()V", at = @At("TAIL"))
    private void aether$startDiscovery(CallbackInfo ci) {
        WebRtcCommunityClient.startListening();
        aether$shownVersion = PanelServers.version();
    }

    @Inject(method = "tick()V", at = @At("HEAD"))
    private void aether$refreshPanelRows(CallbackInfo ci) {
        int version = PanelServers.version();
        if (version != aether$shownVersion) {
            aether$shownVersion = version;
            serverListWidget.setServers(serverList);
        }
    }

    @Inject(method = "updateButtonActivationStates()V", at = @At("TAIL"))
    private void aether$panelRowButtons(CallbackInfo ci) {
        if (aether$selectedIsPanelRow()) {
            buttonEdit.active = false;
            buttonDelete.active = false;
            buttonJoin.active = true;
        }
    }

    // Edit and Delete work on the selected ServerInfo, which a panel row must never reach.
    @Inject(method = "editEntry(Z)V", at = @At("HEAD"), cancellable = true)
    private void aether$noEditOfPanelRow(boolean confirmed, CallbackInfo ci) {
        if (aether$selectedIsPanelRow()) {
            ci.cancel();
        }
    }

    @Inject(method = "removeEntry(Z)V", at = @At("HEAD"), cancellable = true)
    private void aether$noDeleteOfPanelRow(boolean confirmed, CallbackInfo ci) {
        if (aether$selectedIsPanelRow()) {
            ci.cancel();
        }
    }

    // Join, Enter and double click all end here with the row's ServerInfo.
    @Inject(method = "connect(Lnet/minecraft/client/network/ServerInfo;)V", at = @At("HEAD"), cancellable = true)
    private void aether$joinPanelRow(ServerInfo info, CallbackInfo ci) {
        Optional<CommunityServer> server = PanelServers.serverFor(info);
        if (server.isPresent()) {
            WebRtcCommunityClient.join(MinecraftClient.getInstance(), (Screen) (Object) this, server.get());
            ci.cancel();
        }
    }

    @Unique
    private boolean aether$selectedIsPanelRow() {
        return serverListWidget.getSelectedOrNull() instanceof PanelServerEntry;
    }
}
