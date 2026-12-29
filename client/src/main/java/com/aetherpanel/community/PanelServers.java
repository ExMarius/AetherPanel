package com.aetherpanel.community;

import net.minecraft.client.network.ServerInfo;

import java.util.List;
import java.util.Optional;

/**
 * Servers announced by panels, as shown in vanilla Multiplayer.
 * Their ServerInfo objects are never added to ServerList, so servers.dat cannot contain them.
 */
public final class PanelServers {
    /** One row: the announced server and a ServerInfo used only as an identity for the row. */
    public record Entry(CommunityServer server, ServerInfo info) {
    }

    private static volatile List<Entry> entries = List.of();
    private static volatile String signature = "";
    private static volatile int version;

    private PanelServers() {
    }

    /** Replaces the rows. The version changes only when something visible changed. */
    static synchronized void publish(List<CommunityServer> servers) {
        String next = signature(servers);
        if (next.equals(signature)) {
            return;
        }
        List<Entry> built = servers.stream()
                .map(server -> new Entry(server,
                        new ServerInfo(server.name(), WebRtcAddress.of(server), ServerInfo.ServerType.OTHER)))
                .toList();
        entries = built;
        signature = next;
        version++;
    }

    public static List<Entry> entries() {
        return entries;
    }

    public static int version() {
        return version;
    }

    public static boolean hasEntries() {
        return !entries.isEmpty();
    }

    /** The panel server behind a row, matched by identity so a manual server can never match. */
    public static Optional<CommunityServer> serverFor(ServerInfo info) {
        if (info == null) {
            return Optional.empty();
        }
        for (Entry entry : entries) {
            if (entry.info() == info) {
                return Optional.of(entry.server());
            }
        }
        return Optional.empty();
    }

    private static String signature(List<CommunityServer> servers) {
        StringBuilder text = new StringBuilder();
        for (CommunityServer server : servers) {
            text.append(server.id()).append('|').append(server.hostKey()).append('|').append(server.name()).append('|');
            NostrProtocol.Status status = server.status();
            if (status != null) {
                text.append(status.online()).append('|').append(status.players()).append('/')
                        .append(status.maxPlayers()).append('|').append(status.motd()).append('|')
                        .append(status.version());
            }
            text.append('\n');
        }
        return text.toString();
    }
}
