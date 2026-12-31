#!/usr/bin/env python3
"""Live TURN allocation probe.

Tries a real RFC 8656 Allocate handshake (401 challenge, then an
authenticated Allocate) against each candidate demo TURN server and prints
one TURNPROBE line per endpoint: allocated address, TURN error code, or no
reply. A STUN Binding reply only proves reachability; this proves the
server actually grants relay allocations to the credentials we ship.

Run by .github/workflows/turn-live-check.yml from GitHub's network, which
is not either player's network: it separates "endpoint globally dead or
refusing these credentials" from "blocked only on the player's network".
Exits 0 always; the TURNPROBE lines are the result.
"""

import base64
import hashlib
import hmac
import secrets
import socket
import ssl
import struct
import sys
import time

MAGIC_COOKIE = 0x2112A442
MSG_ALLOCATE_REQUEST = 0x0003
MSG_ALLOCATE_SUCCESS = 0x0103
MSG_ALLOCATE_ERROR = 0x0113
ATTR_USERNAME = 0x0006
ATTR_MESSAGE_INTEGRITY = 0x0008
ATTR_ERROR_CODE = 0x0009
ATTR_REALM = 0x0014
ATTR_NONCE = 0x0015
ATTR_XOR_RELAYED_ADDRESS = 0x0016
ATTR_REQUESTED_TRANSPORT = 0x0019
PROTO_UDP = 17
PROTO_TCP = 6


def attr(atype, value):
    pad = (4 - len(value) % 4) % 4
    return struct.pack("!HH", atype, len(value)) + value + b"\x00" * pad


def parse_attrs(body):
    attrs = {}
    i = 0
    while i + 4 <= len(body):
        atype, alen = struct.unpack("!HH", body[i:i + 4])
        value = body[i + 4:i + 4 + alen]
        if len(value) < alen:
            break
        attrs.setdefault(atype, []).append(value)
        i += 4 + alen + ((4 - alen % 4) % 4)
    return attrs


def parse_message(data):
    if len(data) < 20:
        return None, {}
    mtype, mlen = struct.unpack("!HH", data[:4])
    # Top two bits of the first byte must be zero for STUN messages.
    if data[0] & 0xC0:
        return None, {}
    return mtype, parse_attrs(data[20:20 + mlen])


def build_request(mtype, txn, attrs_bytes, integrity_key=None):
    extra = b""
    if integrity_key is not None:
        # The header length covers the MESSAGE-INTEGRITY attribute itself.
        length = len(attrs_bytes) + 24
        header = struct.pack("!HHI", mtype, length, MAGIC_COOKIE) + txn
        mac = hmac.new(integrity_key, header + attrs_bytes, hashlib.sha1).digest()
        extra = attr(ATTR_MESSAGE_INTEGRITY, mac)
    length = len(attrs_bytes) + len(extra)
    header = struct.pack("!HHI", mtype, length, MAGIC_COOKIE) + txn
    return header + attrs_bytes + extra


def xor_address(value, txn):
    if len(value) < 4:
        return "?"
    family = value[1]
    port = struct.unpack("!H", value[2:4])[0] ^ (MAGIC_COOKIE >> 16)
    if family == 1 and len(value) >= 8:
        cookie = struct.pack("!I", MAGIC_COOKIE)
        addr = bytes(a ^ b for a, b in zip(value[4:8], cookie))
        return f"{socket.inet_ntoa(addr)}:{port}"
    return f"port {port}"


def error_code(attrs):
    raw = attrs.get(ATTR_ERROR_CODE, [b""])[0]
    if len(raw) >= 4:
        return raw[2] * 100 + raw[3]
    return -1


class Transport:
    """One connected UDP, TCP, or TLS socket speaking whole STUN messages."""

    def __init__(self, kind, host, port, timeout=6.0):
        self.kind = kind
        self.timeout = timeout
        if kind == "udp":
            self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        else:
            self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(timeout)
        if kind == "udp":
            self.sock.connect((host, port))
        elif kind == "tls":
            context = ssl.create_default_context()
            self.sock = context.wrap_socket(self.sock, server_hostname=host)

    def send(self, data):
        self.sock.sendall(data)

    def recv_message(self):
        if self.kind == "udp":
            return self.sock.recv(2048)
        header = b""
        while len(header) < 20:
            chunk = self.sock.recv(20 - len(header))
            if not chunk:
                raise ConnectionError("connection closed")
            header += chunk
        mlen = struct.unpack("!H", header[2:4])[0]
        body = b""
        while len(body) < mlen:
            chunk = self.sock.recv(mlen - len(body))
            if not chunk:
                raise ConnectionError("connection closed")
            body += chunk
        return header + body

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


def probe(label, kind, host, port, username, password, proto):
    try:
        transport = Transport(kind, host, port)
    except Exception as err:  # DNS failure, refused TCP, TLS failure, ...
        return f"{label}: connect failed: {type(err).__name__}: {err}"
    try:
        txn = secrets.token_bytes(12)
        requested = attr(ATTR_REQUESTED_TRANSPORT, bytes([proto]) + b"\x00" * 3)
        transport.send(build_request(MSG_ALLOCATE_REQUEST, txn, requested))
        mtype, attrs = parse_message(transport.recv_message())
        if mtype == MSG_ALLOCATE_SUCCESS:
            relayed = xor_address(attrs.get(ATTR_XOR_RELAYED_ADDRESS, [b""])[0], txn)
            return f"{label}: allocated without auth ({relayed})"
        if mtype != MSG_ALLOCATE_ERROR:
            return f"{label}: unexpected first response type {mtype:#x}"
        code = error_code(attrs)
        realm = attrs.get(ATTR_REALM, [b""])[0]
        nonce = attrs.get(ATTR_NONCE, [b""])[0]
        if code != 401 or not realm or not nonce:
            return f"{label}: allocate refused with error {code}"
        key = hashlib.md5(f"{username}:{realm.decode('utf-8', 'replace')}:{password}"
                          .encode()).digest()
        auth_attrs = requested
        auth_attrs += attr(ATTR_USERNAME, username.encode())
        auth_attrs += attr(ATTR_REALM, realm)
        auth_attrs += attr(ATTR_NONCE, nonce)
        transport.send(build_request(MSG_ALLOCATE_REQUEST, txn, auth_attrs,
                                     integrity_key=key))
        mtype, attrs = parse_message(transport.recv_message())
        if mtype == MSG_ALLOCATE_SUCCESS:
            relayed = xor_address(attrs.get(ATTR_XOR_RELAYED_ADDRESS, [b""])[0], txn)
            return f"{label}: allocated ({relayed})"
        return f"{label}: authenticated allocate refused with error {error_code(attrs)}"
    except socket.timeout:
        return f"{label}: no reply (timeout)"
    except Exception as err:
        return f"{label}: probe failed: {type(err).__name__}: {err}"
    finally:
        transport.close()


def metered_credentials():
    username = f"{int(time.time()) + 24 * 60 * 60}:aetherpanel"
    credential = base64.b64encode(
        hmac.new(b"openrelayprojectsecret", username.encode(), hashlib.sha1).digest()
    ).decode()
    return username, credential


def main():
    metered_user, metered_pass = metered_credentials()
    candidates = [
        ("metered-udp80", "udp", "staticauth.openrelay.metered.ca", 80,
         metered_user, metered_pass, PROTO_UDP),
        ("freeturn-udp3478", "udp", "freeturn.net", 3478,
         "free", "free", PROTO_UDP),
        ("evanbrass-udp3478-guest", "udp", "turn.evan-brass.net", 3478,
         "guest", "password", PROTO_UDP),
        ("evanbrass-udp3478-user", "udp", "turn.evan-brass.net", 3478,
         "user", "password", PROTO_UDP),
        ("evanbrass-tcp3478-guest", "tcp", "turn.evan-brass.net", 3478,
         "guest", "password", PROTO_TCP),
        ("evanbrass-tls443-guest", "tls", "turn.evan-brass.net", 443,
         "guest", "password", PROTO_TCP),
    ]
    for candidate in candidates:
        line = probe(*candidate)
        print(f"TURNPROBE {line}", flush=True)
        print(f"::notice::TURNPROBE {line}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
