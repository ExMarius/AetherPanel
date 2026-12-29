"""Stand-in for a Minecraft server in the bridge test: answers the status protocol only.

Usage: mc_status_stub.py <port>. Listens on 127.0.0.1 and answers one status
request and one ping per connection, the way a Minecraft server does. It is not
Paper and does not join players. Only for the CI bridge test.
"""
import json
import socket
import socketserver
import sys

STATUS = {
    "version": {"name": "1.21.1", "protocol": 767},
    "players": {"max": 20, "online": 0},
    "description": {"text": "AetherCI status stub"},
}


def read_exact(sock, count):
    data = b""
    while len(data) < count:
        chunk = sock.recv(count - len(data))
        if not chunk:
            raise EOFError("client closed the connection")
        data += chunk
    return data


def read_varint(sock):
    value, shift = 0, 0
    while True:
        byte = read_exact(sock, 1)[0]
        value |= (byte & 0x7F) << shift
        if not byte & 0x80:
            return value
        shift += 7
        if shift > 35:
            raise ValueError("VarInt too long")


def write_varint(value):
    out = bytearray()
    while True:
        if value & ~0x7F == 0:
            out.append(value)
            return bytes(out)
        out.append((value & 0x7F) | 0x80)
        value >>= 7


def read_packet(sock):
    length = read_varint(sock)
    if length > 65536:
        raise ValueError("packet too large")
    body = read_exact(sock, length)
    # The packet id is the first VarInt of the body.
    index, value, shift = 0, 0, 0
    while True:
        byte = body[index]
        index += 1
        value |= (byte & 0x7F) << shift
        if not byte & 0x80:
            break
        shift += 7
    return value, body[index:]


def send_packet(sock, packet_id, payload):
    body = write_varint(packet_id) + payload
    sock.sendall(write_varint(len(body)) + body)


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        sock = self.request
        print(f"[stub] connection from {self.client_address}", flush=True)
        try:
            packet_id, body = read_packet(sock)  # handshake, id 0x00
            print(f"[stub] first packet id={packet_id} bytes={len(body)}", flush=True)
            if packet_id != 0:
                return
            packet_id, _ = read_packet(sock)  # status request, id 0x00 with no payload
            print(f"[stub] status request id={packet_id}", flush=True)
            text = json.dumps(STATUS, separators=(",", ":")).encode("utf-8")
            send_packet(sock, 0, write_varint(len(text)) + text)
            packet_id, payload = read_packet(sock)  # ping, id 0x01 with a long
            print(f"[stub] ping id={packet_id}", flush=True)
            if packet_id == 1:
                send_packet(sock, 1, payload[:8])
        except (EOFError, OSError, ValueError, IndexError) as error:
            print(f"[stub] closed: {error!r}", flush=True)
            return
        print("[stub] answered status and ping", flush=True)


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


if __name__ == "__main__":
    port = int(sys.argv[1])
    with Server(("127.0.0.1", port), Handler) as server:
        server.serve_forever()
