"""CI helper: prints Minecraft 1.21.1 (Yarn-named) class signatures and bytecode as annotations.

Minecraft code is not committed. The Yarn-named merged jar that Loom cached is read with
javap, only so the mixin targets can be checked. Output goes to notice annotations.
"""
import glob
import os
import subprocess
import sys

CLASSES = [
    "net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget",
    "net.minecraft.client.gui.screen.multiplayer.MultiplayerServerListWidget$ServerEntry",
    "net.minecraft.client.gui.screen.multiplayer.MultiplayerScreen",
]
CHUNK = 12000
MAX_ANNOTATIONS = 45


def escape(message):
    # Workflow commands need %, CR and LF escaped, or the annotation is cut short.
    return message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def notice(text):
    print("::notice::" + escape(text))


def find_jar(roots):
    for root in roots:
        for path in glob.glob(os.path.join(root, "**", "minecraft-merged-1.21.1-*.jar"), recursive=True):
            if not path.endswith(".jar.backup") and "sources" not in os.path.basename(path):
                return path
    return None


def javap(jar, cls, extra):
    result = subprocess.run(["javap", "-p", *extra, "-classpath", jar, cls],
                            capture_output=True, text=True)
    return result.stdout + result.stderr


def main():
    roots = sys.argv[1:] or [os.path.expanduser("~/.gradle")]
    jar = find_jar(roots)
    notice("merged jar: " + str(jar))
    if jar is None:
        return
    emitted = 0
    for cls in CLASSES:
        for label, extra in (("signatures", []), ("bytecode", ["-c"])):
            text = javap(jar, cls, extra)
            parts = [text[i:i + CHUNK] for i in range(0, len(text), CHUNK)] or [""]
            for index, part in enumerate(parts, 1):
                if emitted >= MAX_ANNOTATIONS:
                    notice("annotation limit reached")
                    return
                emitted += 1
                notice(f"JAVAP {cls} {label} {index}/{len(parts)}\n{part}")
    notice("emitted " + str(emitted) + " annotations")


if __name__ == "__main__":
    main()
