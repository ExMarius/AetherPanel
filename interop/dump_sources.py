"""CI helper: prints Minecraft 1.21.1 (Yarn-named) class members as annotations.

Minecraft code is not committed. The Yarn-named merged jar that Loom cached is read with
javap, only so the mixin targets can be checked. Only the listed members are printed.
Error-level annotations are used because GitHub keeps more of them than notices.
"""
import glob
import os
import re
import subprocess
import sys

# (class, member names). Only call sites and ServerInfo field accesses are printed.
TARGETS = [
    ("net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget",
     ["updateEntries", "setServers", "setSelected"]),
    ("net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget$ServerEntry",
     ["render", "update", "mouseClicked", "canConnect", "getNarration"]),
    ("net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen",
     ["connect", "updateButtonActivationStates", "select", "refresh", "init"]),
]
CHUNK = 3000
MAX_ANNOTATIONS = 40
MEMBER = re.compile(r"^  \S.*\);$|^  \S.*;$")


def escape(message):
    # Workflow commands need %, CR and LF escaped, or the annotation is cut short.
    return message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def emit(text):
    print("::error::" + escape(text))


def find_jar(root):
    for path in glob.glob(os.path.join(root, "**", "minecraft-merged-1.21.1-*.jar"), recursive=True):
        if not path.endswith(".jar.backup") and "sources" not in os.path.basename(path):
            return path
    return None


def javap(jar, cls):
    result = subprocess.run(["javap", "-p", "-c", "-classpath", jar, cls],
                            capture_output=True, text=True)
    return result.stdout + result.stderr


def members(text):
    """Splits javap -c output into (signature, body) blocks."""
    blocks, current = [], None
    for line in text.splitlines():
        if MEMBER.match(line) and "(" in line:
            if current:
                blocks.append(current)
            current = [line.strip(), []]
        elif current is not None:
            current[1].append(line)
    if current:
        blocks.append(current)
    return [(sig, "\n".join(body)) for sig, body in blocks]


KEEP = re.compile(r"invoke|ServerInfo|Pinger|Status|Button|getfield .*Widget|putfield|ifeq|ifne|ifnull|ifnonnull|if_")


def selected(text, names):
    out = []
    for sig, body in members(text):
        name = sig.split("(")[0].split()[-1]
        if name in names:
            lines = [line.strip() for line in body.splitlines() if KEEP.search(line)]
            short = [re.sub(r"\s+// ", "  // ", line) for line in lines]
            out.append(sig + "\n" + "\n".join(short))
    return out


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/.gradle")
    jar = find_jar(root)
    emit("merged jar: " + str(jar))
    if jar is None:
        return
    emitted = 0
    for cls, names in TARGETS:
        text = javap(jar, cls)
        pieces = selected(text, names)
        pieces.insert(0, "CLASS " + cls + " (" + str(len(text)) + " chars)")
        for piece in pieces:
            for i in range(0, len(piece), CHUNK):
                if emitted >= MAX_ANNOTATIONS:
                    emit("annotation limit reached")
                    return
                emitted += 1
                emit(piece[i:i + CHUNK])
    emit("emitted " + str(emitted) + " annotations")


if __name__ == "__main__":
    main()
