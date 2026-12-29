package com.aetherpanel.community;

import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;

class TailcatProcessTest {
    @Test
    void parsesTailcatForwardListener() {
        assertEquals("127.0.0.1:49152", TailcatProcess.parseForwardAddress(
                "# forwarding 127.0.0.1:49152 -> remote localhost:25565"));
    }

    @Test
    void ignoresUnrelatedTailcatOutput() {
        assertNull(TailcatProcess.parseForwardAddress("# Selected bootstrap relay region 302"));
        assertNull(TailcatProcess.parseForwardAddress("tailcat forward 25565"));
    }

    @Test
    void usesThePublishedServerPort() {
        assertEquals("0:25566", TailcatProcess.portMapping(25566));
    }
}
