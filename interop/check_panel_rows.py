"""CI guard: panel rows must never reach ServerList (servers.dat).

Reads the compiled client classes (Yarn names, before Loom remaps them) with javap and fails
if any AetherPanel class calls a ServerList method that adds, removes, reorders or saves.
"""
import glob
import os
import subprocess
import sys

FORBIDDEN = ["add", "remove", "set", "swapEntries", "saveFile", "tryUnhide", "loadFile"]
OWN_PREFIX = "com/aetherpanel/community/"


def main(classes_dir):
    files = glob.glob(os.path.join(classes_dir, OWN_PREFIX + "**", "*.class"), recursive=True)
    if not files:
        print("no compiled classes under " + classes_dir)
        return 1
    failures = []
    for path in sorted(files):
        name = os.path.relpath(path, classes_dir)[:-len(".class")].replace(os.sep, ".")
        text = subprocess.run(["javap", "-c", "-p", "-cp", classes_dir, name],
                              capture_output=True, text=True, check=True).stdout
        for line in text.splitlines():
            if "ServerList." not in line or "Method" not in line:
                continue
            method = line.split("ServerList.", 1)[1].split(":", 1)[0].split("(")[0]
            if method in FORBIDDEN:
                failures.append(name + ": " + line.strip())
    print("checked %d classes" % len(files))
    for failure in failures:
        print("FORBIDDEN ServerList call: " + failure)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1] if len(sys.argv) > 1 else "client/build/classes/java/main"))
