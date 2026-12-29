package com.aetherpanel.community;

import com.google.gson.Gson;
import org.junit.jupiter.api.Test;

import static org.junit.jupiter.api.Assertions.assertEquals;

class RegistryClientTest {
    @Test
    void deserializesPublishedServerEntries() {
        RegistryClient.ServerEntry[] entries = new Gson().fromJson(
                "[{\"id\":\"abc123\",\"name\":\"Survival\","
                        + "\"address\":\"tcABCDEFGHIJKLMNOP\",\"port\":25565}]",
                RegistryClient.ServerEntry[].class);

        assertEquals(1, entries.length);
        assertEquals("abc123", entries[0].id());
        assertEquals("Survival", entries[0].name());
        assertEquals("tcABCDEFGHIJKLMNOP", entries[0].address());
        assertEquals(25565, entries[0].port());
    }
}
