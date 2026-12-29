package com.aetherpanel.community.mixin;

import com.aetherpanel.community.PanelServerEntry;
import com.aetherpanel.community.PanelServers;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen;
import net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget;
import net.minecraft.client.gui.widget.EntryListWidget;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/**
 * Puts the panel rows at the top of the list. They are added before the manual servers, and
 * the manual servers keep their own ServerList indexes; the panel rows are never in ServerList.
 */
@Mixin(MultiplayerServerListWidget.class)
abstract class MultiplayerServerListWidgetMixin {
    @Shadow
    private MultiplayerScreen screen;

    @Shadow
    protected abstract int addEntry(EntryListWidget.Entry entry);

    // Injected after clearEntries() and before the first forEach, which adds the manual servers.
    @Inject(method = "updateEntries()V",
            at = @At(value = "INVOKE", target = "Ljava/util/List;forEach(Ljava/util/function/Consumer;)V", ordinal = 0))
    private void aether$addPanelEntries(CallbackInfo ci) {
        MultiplayerServerListWidget self = (MultiplayerServerListWidget) (Object) this;
        for (PanelServers.Entry entry : PanelServers.entries()) {
            this.addEntry(new PanelServerEntry(self, screen, entry.info(), entry.server()));
        }
    }
}
