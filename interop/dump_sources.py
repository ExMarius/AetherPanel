"""CI helper: prints selected decompiled Minecraft sources as notice annotations.

Minecraft source is not committed. It is read from the Loom sources jar and only
echoed into the CI log/annotations so the mixin targets can be checked against it.
"""
import glob
import os
import sys
import zipfile

WANTED = [
    "net/minecraft/client/gui/screen/multiplayer/MultiplayerServerListWidget.java",
    "net/minecraft/client/gui/screen/multiplayer/MultiplayerScreen.java",
]
CHUNK = 12000
MAX_ANNOTATIONS = 45


def escape(message):
    # Workflow commands need %, CR and LF escaped, or the annotation is cut short.
    return message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def find_jars(root):
    return [p for p in glob.glob(os.path.join(root, "**", "*.jar"), recursive=True)
            if "sources" in os.path.basename(p)]


def main():
    roots = sys.argv[1:] or [os.path.expanduser("~/.gradle"), "client"]
    jars = []
    for root in roots:
        jars += find_jars(root)
    emitted = 0
    # Report where Loom put Minecraft files, so the target can be found on the next run.
    seen = []
    for root in roots:
        for path in glob.glob(os.path.join(root, "**", "*inecraft*"), recursive=True):
            if os.path.isfile(path) and len(seen) < 25:
                seen.append(path)
    for path in seen:
        print("::notice::minecraft file " + escape(path))
    print("::notice::sources jars found: " + str(len(jars)))
    for jar in jars[:12]:
        print("::notice::jar " + escape(jar))
    # Prefer jars that actually contain the target classes.
    ordered = sorted(jars, key=lambda j: ("minecraft" not in j.lower(), len(j)))
    for jar in ordered[:6]:
        with zipfile.ZipFile(jar) as z:
            names = set(z.namelist())
            for name in WANTED:
                if name not in names:
                    continue
                text = z.read(name).decode("utf-8", "replace")
                parts = [text[i:i + CHUNK] for i in range(0, len(text), CHUNK)]
                for index, part in enumerate(parts, 1):
                    if emitted >= MAX_ANNOTATIONS:
                        print("::notice::annotation limit reached")
                        return
                    emitted += 1
                    header = f"SRC {name} part {index}/{len(parts)}\n"
                    print("::notice::" + escape(header + part))
    print("::notice::emitted " + str(emitted) + " annotations")


if __name__ == "__main__":
    main()
