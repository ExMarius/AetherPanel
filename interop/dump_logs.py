"""Prints the bridge test logs as GitHub error annotations (CI helper, not part of the panel).

GitHub shows only a few annotations per step, so the lines are packed into a few
large ones. Noisy WebRTC ICE lines are left out.
"""
import re
import sys

NOISE = re.compile(r"ICE|udp|mDNS|pingAll|Looping|signaling state|Setting new|controlled\]")
CHUNK = 3000
MAX_CHUNKS = 9

for path in sys.argv[1:]:
    try:
        lines = open(path, encoding="utf-8", errors="replace").read().splitlines()
    except OSError:
        print(f"::error::{path}: not written")
        continue
    kept = [re.sub(r"\x1b\[[0-9;]*m", "", line)[:400] for line in lines if not NOISE.search(line)]
    text = " | ".join(kept) or "(empty)"
    chunks = [text[i:i + CHUNK] for i in range(0, len(text), CHUNK)][:MAX_CHUNKS]
    for index, chunk in enumerate(chunks):
        print(f"::error::{path.split('/')[-1]} [{index + 1}/{len(chunks)}] {chunk}")
