package com.aetherpanel.community;

import net.fabricmc.loader.api.entrypoint.PreLaunchEntrypoint;

/**
 * Runs before Minecraft loads its networking classes.
 *
 * Some networks hand the machine an IPv6 address whose traffic silently
 * blackholes (seen in the field on ConnMan-managed antiX installs: DNS
 * answers IPv6 first, the TCP connect times out after 10s, and
 * java.net.http retries the same dead address forever because it tries
 * addresses sequentially). Prefer IPv4 so relay connections use the
 * address family that actually works on such networks.
 */
public final class WebRtcPreLaunch implements PreLaunchEntrypoint {
    @Override
    public void onPreLaunch() {
        System.setProperty("java.net.preferIPv4Stack", "true");
    }
}
