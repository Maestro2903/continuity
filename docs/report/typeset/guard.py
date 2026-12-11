#!/usr/bin/env python3
"""guard.py ORIGINAL REWRITE -- report facts that a rewrite dropped (URLs, versions, dates, numbers, tags, sections)."""
import re, sys
a, b = (open(p).read() for p in sys.argv[1:3])
URL = r"https?://[^\s`<>)\]|\"']+"
def norm(u): return u.rstrip(".,;:)")
ua, ub = {norm(u) for u in re.findall(URL, a)}, {norm(u) for u in re.findall(URL, b)}
tok = r"\b(?:\d+\.\d+(?:\.\d+)*|\d{4}-\d{2}-\d{2}|\d+(?:[.,]\d+)?\s?(?:%|GB|TB|TiB|GiB|MB|KiB|MiB|ms|Mbps|fps|pt))\b"
na, nb = set(re.findall(tok, a)), set(re.findall(tok, b))
tags = r"\[(?:V-mirror|V|S|E|A|P|X|Q)\]"
print(f"words {len(a.split())} -> {len(b.split())}; URLs {len(ua)} -> {len(ub)} (missing {len(ua - ub)}); "
      f"numbers missing {len(na - nb)}/{len(na)}; tags {len(re.findall(tags, a))} -> {len(re.findall(tags, b))}; "
      f"headings {len(re.findall(r'(?m)^#', a))} -> {len(re.findall(r'(?m)^#', b))}; em-dashes {b.count('—')}")
for u in sorted(ua - ub)[:40]: print("  missing URL:", u)
print("  missing numbers:", ", ".join(sorted(na - nb)[:60]))
