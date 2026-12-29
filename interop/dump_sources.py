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
# Annotations hold only about 15 KB per job, so only the members needed for the mixins are printed.
# (class, methods with bytecode, or None for no bytecode)
TARGETS = [
    (MULTI + "MultiplayerScreen", ["removeEntry", "editEntry", "select", "updateButtonActivationStates"]),
    (MULTI + "MultiplayerServerListWidget$ServerEntry", ["swapEntries", "keyPressed"]),
    ("net.minecraft.client.option.ServerList", ["remove", "swap", "add"]),
]
SIGNATURES = [
    "net.minecraft.client.option.ServerList",
    "net.minecraft.client.network.ServerInfo",
]
CHUNK = 2400
MAX_ANNOTATIONS = 12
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


def compact(text):
    text = re.sub(r"net/minecraft/client/gui/screen/multiplayer/", "MP/", text)
    text = re.sub(r"net/minecraft/client/gui/", "gui/", text)
    text = re.sub(r"net/minecraft/client/", "c/", text)
    text = re.sub(r"net/minecraft/", "m/", text)
    text = re.sub(r"\s+(#\d+|\d+)\s+//", "", text)
    text = re.sub(r"(Method|Field|InterfaceMethod|class) ", "", text)
    text = re.sub(r":\(.*$", "", text, flags=re.M)
    return re.sub(r"\n\s*\n", "\n", text)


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
    pieces = []
    for cls in SIGNATURES:
        pieces.append("SIG " + cls.split(".")[-1] + "\n" + summary(javap(jar, cls, False)))
    for cls, names in TARGETS:
        for piece in bytecode(javap(jar, cls, True), names):
            pieces.append(cls.split(".")[-1] + "\n" + compact(piece))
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
