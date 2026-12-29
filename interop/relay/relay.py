"""Minimal local Nostr relay for the WebRTC interop test.

Stores events in memory, answers REQ with matching stored events followed by
EOSE, and forwards new events to open subscriptions. It does not verify
signatures: the peers do, and the test checks what they receive.
Only for local tests; never used by the panel or the mod.
"""
import asyncio
import json
import sys

import websockets

events = []
subscriptions = {}  # websocket -> {sub_id: [filters]}


def matches(event, flt):
    if "kinds" in flt and event["kind"] not in flt["kinds"]:
        return False
    if "authors" in flt and event["pubkey"] not in flt["authors"]:
        return False
    if "ids" in flt and event["id"] not in flt["ids"]:
        return False
    if "since" in flt and event["created_at"] < flt["since"]:
        return False
    for key, wanted in flt.items():
        if key.startswith("#"):
            name = key[1:]
            values = {tag[1] for tag in event["tags"] if len(tag) > 1 and tag[0] == name}
            if not values.intersection(wanted):
                return False
    return True


async def send(ws, message):
    try:
        await ws.send(json.dumps(message))
    except websockets.ConnectionClosed:
        pass


async def handler(ws):
    subscriptions[ws] = {}
    try:
        async for raw in ws:
            message = json.loads(raw)
            kind = message[0]
            if kind == "EVENT":
                event = message[1]
                events.append(event)
                await send(ws, ["OK", event["id"], True, ""])
                delivered = 0
                for peer, subs in list(subscriptions.items()):
                    for sub_id, filters in list(subs.items()):
                        if any(matches(event, f) for f in filters):
                            delivered += 1
                            await send(peer, ["EVENT", sub_id, event])
                print(f"[relay] kind {event['kind']} delivered to {delivered} subscription(s)", flush=True)
            elif kind == "REQ":
                sub_id = message[1]
                filters = message[2:]
                subscriptions[ws][sub_id] = filters
                for event in list(events):
                    if any(matches(event, f) for f in filters):
                        await send(ws, ["EVENT", sub_id, event])
                await send(ws, ["EOSE", sub_id])
            elif kind == "CLOSE":
                subscriptions[ws].pop(message[1], None)
    except (json.JSONDecodeError, IndexError, KeyError, TypeError) as error:
        print(f"[relay] bad message: {error}", flush=True)
    finally:
        subscriptions.pop(ws, None)


async def main(port):
    async with websockets.serve(handler, "127.0.0.1", port):
        print(f"[relay] listening on ws://127.0.0.1:{port}", flush=True)
        await asyncio.Future()


if __name__ == "__main__":
    asyncio.run(main(int(sys.argv[1]) if len(sys.argv) > 1 else 7777))
