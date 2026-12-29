package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import java.util.ArrayList;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;

class CommunityDirectoryTest {
    @Test
    void announcementWithoutPortIsListed() {
        // A panel announcement has no port (by design). It must still appear in the list.
        List<CommunityServer> seen = new ArrayList<>();
        try (CommunityDirectory directory = new CommunityDirectory(seen::add, message -> { }, error -> { })) {
            NostrProtocol.Identity panel = NostrProtocol.newIdentity();
            String json = "{\"v\":1,\"type\":\"announce\",\"from\":\"" + panel.publicKey()
                    + "\",\"session\":\"session-1\",\"name\":\"Test server\",\"online\":true,"
                    + "\"players\":1,\"max\":20,\"motd\":\"hi\",\"version\":\"1.21.1\"}";
            NostrProtocol.Event event = NostrProtocol.sign(panel, NostrProtocol.rootTopic(), json);

            directory.acceptEvent(event);

            assertEquals(1, directory.entries().size());
            CommunityServer server = directory.entries().get(0);
            assertEquals("session-1", server.id());
            assertEquals("Test server", server.name());
            assertEquals(panel.publicKey(), server.hostKey());
            assertEquals(0, server.port());
        }
    }
}
