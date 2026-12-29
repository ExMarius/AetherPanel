"""Checks JUnit XML from the Gradle test run and prints a summary (CI helper, not part of the panel).

Usage: check_junit.py <xml-glob> <expected-tests>. Exits 1 when a test failed,
errored, was skipped, or when fewer tests ran than expected.
"""
import glob
import sys
import xml.etree.ElementTree as ET

pattern, expected = sys.argv[1], int(sys.argv[2])
files = sorted(glob.glob(pattern))
tests = failures = errors = skipped = 0
for path in files:
    suite = ET.parse(path).getroot()
    tests += int(suite.get("tests", 0))
    failures += int(suite.get("failures", 0))
    errors += int(suite.get("errors", 0))
    skipped += int(suite.get("skipped", 0))
    for case in suite.iter("testcase"):
        for child in case:
            if child.tag in ("failure", "error", "skipped"):
                print(f"::error::{case.get('name')}: {child.tag} {(child.get('message') or '')[:300]}")
for path in files:
    suite = ET.parse(path).getroot()
    for node in suite.iter("system-out"):
        for line in (node.text or "").splitlines()[:200]:
            print("::notice::" + line[:300])
summary = f"BRIDGE tests={tests} skipped={skipped} failures={failures} errors={errors} expected={expected}"
print(f"::notice::{summary}")
print(summary)
ok = files and tests == expected and skipped == 0 and failures == 0 and errors == 0
sys.exit(0 if ok else 1)
