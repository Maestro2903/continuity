#!/usr/bin/env python3
"""Report words whose boxes overlap other words (text drawn over text) on any page of a PDF."""
import re, subprocess, sys
from xml.etree import ElementTree as ET
pdf = sys.argv[1]
xml = subprocess.run(["pdftotext", "-bbox", pdf, "-"], capture_output=True, text=True).stdout
xml = re.sub(r"<!DOCTYPE[^>]*>", "", xml)
root = ET.fromstring(xml.replace("&nbsp;", " "))
ns = {"x": "http://www.w3.org/1999/xhtml"}
hits = []
for n, page in enumerate(root.iter("{http://www.w3.org/1999/xhtml}page"), 1):
    words = [(float(w.get("xMin")), float(w.get("yMin")), float(w.get("xMax")), float(w.get("yMax")), w.text or "")
             for w in page.iter("{http://www.w3.org/1999/xhtml}word")]
    words.sort(key=lambda b: b[1])
    for i, a in enumerate(words):
        for b in words[i + 1:]:
            if b[1] > a[3]:
                break
            ix = min(a[2], b[2]) - max(a[0], b[0]); iy = min(a[3], b[3]) - max(a[1], b[1])
            if ix > 1.0 and iy > 1.5:
                small = min((a[2] - a[0]) * (a[3] - a[1]), (b[2] - b[0]) * (b[3] - b[1])) or 1
                if ix * iy / small > 0.3:
                    hits.append((n, a[4], b[4]))
print(f"{len(hits)} overlapping word pairs")
for h in hits[:30]:
    print("  page", h[0], repr(h[1]), "x", repr(h[2]))
