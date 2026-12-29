package com.aetherpanel.community.mixin;

import com.aetherpanel.community.PanelServerEntry;
import com.aetherpanel.community.PanelServers;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget.ServerEntry;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

import java.util.ArrayList;
import java.util.List;

/**
 * Puts the panel rows first in the widget's list of rows. updateEntries() adds that list in
 * order, so the rows appear at the top. The panel rows are never in ServerList, and the manual
 * servers keep their ServerList indexes.
 */
@Mixin(MultiplayerServerListWidget.class)
abstract class MultiplayerServerListWidgetMixin {
    @Shadow
    private MultiplayerScreen screen;

    @Shadow
    private List<ServerEntry> servers;

    @Inject(method = "updateEntries()V", at = @At("HEAD"))
    private void aether$placePanelRowsFirst(CallbackInfo ci) {
        MultiplayerServerListWidget self = (MultiplayerServerListWidget) (Object) this;
        // Idempotent: rows from an earlier update are replaced, never duplicated.
        servers.removeIf(entry -> entry instanceof PanelServerEntry);
        List<ServerEntry> rows = new ArrayList<>();
        for (PanelServers.Entry entry : PanelServers.entries()) {
            rows.add(new PanelServerEntry(self, screen, entry.info(), entry.server()));
        }
        servers.addAll(0, rows);
    }
}
