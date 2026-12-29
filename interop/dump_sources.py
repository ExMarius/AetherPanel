"""CI helper: prints Minecraft 1.21.1 (Yarn-named) class members as error annotations.

Minecraft code is not committed. The Yarn-named merged jar that Loom cached is read with
javap, only to check mixin targets. Nothing from Minecraft is stored in the repository.
"""
import glob
import os
import re
import subprocess
import sys

MULTI = "net.minecraft.client.gui.screen.multiplayer."
# (class, methods to print with bytecode; "*" = all methods; None = signatures only)
TARGETS = [
    (MULTI + "MultiplayerScreen", ["removeEntry", "editEntry", "connect", "select", "updateButtonActivationStates"]),
    (MULTI + "MultiplayerServerListWidget", ["updateEntries", "keyPressed", "swapEntries", "setSelected"]),
    (MULTI + "MultiplayerServerListWidget$ServerEntry", ["mouseClicked", "keyPressed", "swapEntries", "getServer", "canConnect"]),
    ("net.minecraft.client.option.ServerList", "*"),
    ("net.minecraft.client.network.ServerInfo", None),
]
CHUNK = 2500
MAX_ANNOTATIONS = 150
MEMBER = re.compile(r"^  \S.*\);$|^  \S.*;$")
KEEP = re.compile(r"invoke|Field|putfield|getfield|if_|ifeq|ifne|ifnull|ifnonnull|tableswitch|new ")


def escape(message):
    return message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def emit(text):
    print("::error::" + escape(text))


def find_jar(root):
    for path in glob.glob(os.path.join(root, "**", "minecraft-merged-1.21.1-*.jar"), recursive=True):
        if not path.endswith(".jar.backup") and "sources" not in os.path.basename(path):
            return path
    return None


def javap(jar, cls, code):
    args = ["javap", "-p", "-classpath", jar, cls]
    if code:
        args.insert(2, "-c")
    result = subprocess.run(args, capture_output=True, text=True)
    return result.stdout + result.stderr


def members(text):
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


def summary(text):
    """Field lines and method signatures, without bytecode."""
    return "\n".join(line.strip() for line in text.splitlines()
                     if line.startswith("  ") and not line.startswith("    ")
                     and not line.strip().startswith("Code") and "static {}" not in line)


def bytecode(text, names):
    # Names may be given as "name" or with a parameter type list; match on the name only.
    out = []
    for sig, body in members(text):
        name = sig.split("(")[0].split()[-1]
        if names == "*" or name in names:
            lines = [re.sub(r"\s+// ", "  // ", l.strip()) for l in body.splitlines() if KEEP.search(l)]
            out.append(sig + "\n" + "\n".join(lines))
    return out


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/.gradle")
    jar = find_jar(root)
    emit("merged jar: " + str(jar))
    if jar is None:
        return
    emitted = 0
    pieces = []
    for cls, names in TARGETS:
        sig_text = javap(jar, cls, False)
        pieces.append("SIGNATURES " + cls.split(".")[-1] + "\n" + summary(sig_text))
        if names is not None:
            for piece in bytecode(javap(jar, cls, True), names):
                pieces.append(cls.split(".")[-1] + "\n" + piece)
    chunks = []
    for piece in pieces:
        chunks.extend(piece[i:i + CHUNK] for i in range(0, len(piece), CHUNK))
    total = len(chunks)
    for number, chunk in enumerate(chunks, 1):
        if number > MAX_ANNOTATIONS:
            emit("annotation limit reached at " + str(MAX_ANNOTATIONS))
            return
        emit("[%d/%d] %s" % (number, total, chunk))
    emit("[end] " + str(total) + " chunks")


if __name__ == "__main__":
    main()
