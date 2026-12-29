"""Prints the interop test result as GitHub annotations (CI helper, not part of the panel)."""
import glob
import re

for path in glob.glob('client/build/test-results/test/*Interop*.xml'):
    text = open(path, encoding='utf-8', errors='replace').read()
    head = re.search(r'<testsuite [^>]*>', text)
    print('::notice::' + (head.group(0)[:400] if head else path))
    for line in text.splitlines():
        if 'INTEROP' in line or '<failure' in line or '<skipped' in line:
            print('::notice::' + line.strip()[:400])
