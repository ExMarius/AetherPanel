package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;

class CommunityClientConnectionTest {
    @Test
    void hostReasonsArePlain() {
        assertEquals("the server is offline or not listed",
                CommunityClientConnection.describeHostReason("not_listed"));
        assertEquals("no direct path between the networks (the relay could not be reached either)",
                CommunityClientConnection.describeHostReason("direct_connection_failed"));
        assertEquals("the host did not answer in time (host overloaded or an older panel build?)",
                CommunityClientConnection.describeHostReason("setup_timeout"));
        assertEquals("the host could not start the connection (is the host panel up to date?)",
                CommunityClientConnection.describeHostReason("host_error"));
        assertEquals("host closed the connection",
                CommunityClientConnection.describeHostReason(null));
    }
}
