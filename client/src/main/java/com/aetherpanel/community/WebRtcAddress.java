package com.aetherpanel.community;

import java.util.regex.Pattern;

/**
 * Address form for servers joined over WebRTC: {@code webrtc:<panel key>/<session>}.
 * It carries the panel key and the announced session only, never an IP, port or invitation.
 */
public final class WebRtcAddress {
    public static final String PREFIX = "webrtc:";
    private static final Pattern FORM = Pattern.compile("webrtc:[0-9a-f]{64}/[A-Za-z0-9_-]{1,128}");

    private WebRtcAddress() {
    }

    public static String of(CommunityServer server) {
        return PREFIX + server.hostKey() + "/" + server.id();
    }

    public static boolean isValid(String address) {
        return address != null && FORM.matcher(address).matches();
    }
}
