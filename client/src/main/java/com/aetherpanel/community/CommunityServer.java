package com.aetherpanel.community;

/** A server announced by another AetherPanel Fabric instance. */
public record CommunityServer(String id, String name, String hostKey, int port, long lastSeen,
                              String tailcatAddress, NostrProtocol.Status status) {
    public CommunityServer(String id, String name, String hostKey, int port, long lastSeen) {
        this(id, name, hostKey, port, lastSeen, null, null);
    }

    public CommunityServer(String id, String name, String hostKey, int port, long lastSeen, String tailcatAddress) {
        this(id, name, hostKey, port, lastSeen, tailcatAddress, null);
    }

    public CommunityServer {
        if (id == null || id.isBlank() || id.length() > 256) {
            throw new IllegalArgumentException("Invalid community server id");
        }
        if (name == null || name.isBlank() || name.length() > 80) {
            throw new IllegalArgumentException("Invalid community server name");
        }
        if (hostKey == null || !hostKey.matches("[0-9a-f]{64}")) {
            throw new IllegalArgumentException("Invalid community host key");
        }
        // 0 means the port is not published (WebRTC announcements never carry one).
        if (port < 0 || port > 65535) {
            throw new IllegalArgumentException("Invalid community server port");
        }
    }

    public CommunityServer withLastSeen(long seen) {
        return new CommunityServer(id, name, hostKey, port, seen, tailcatAddress, status);
    }
}
