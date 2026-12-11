#!/usr/bin/env python3
"""Typeset the ProjectContinuity developer report chapters (NN-*.md) into one PDF with Typst.

Pipeline: Mermaid blocks -> vector PDFs (headless Chrome) -> raw URLs become numbered sources per chapter ->
tables with >= 8 columns become entry cards -> pandoc (gfm -> typst) -> table widths from content -> typst compile.

  python3 -I docs/report/typeset/build.py   # writes docs/report/ProjectContinuity-Developer-Report.pdf
"""
import hashlib, html, json, re, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
T = ROOT / "typeset"
DIA, GEN = T / "diagrams", T / "gen"
DIMS = {}
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
PDF_EXCLUDE = set()
DOCS = sorted(p for p in ROOT.glob("[01][0-9]-*.md") if p.name[:2] not in PDF_EXCLUDE)
OUT = ROOT / "ProjectContinuity-Developer-Report.pdf"
CARD_MIN_COLS = 8
MAXW, MAXH = 164, 190   # mm available to a diagram: text width, about half a page tall
LEAD, AGY = "Lead (Claude Code)", "Antigravity (Gemini 4 Hydrogen, high)"
R4 = "final review R4b (Antigravity, Gemini 4 Hydrogen xhigh)"
CHAPTERS = {}


def normalise_opening(md):
    lines = md.split("\n")
    m = re.match(r"^#\s*(\d\d)\s*[·\-–]\s*(.+)$", lines[0])
    if m:
        lines[0] = f"# {m.group(1)} · {m.group(2).strip()}"
    md = "\n".join(lines)
    md = re.sub(r"(?m)^\*?(Status: Final Deliverable[^\n]*|Version 1\.0 · (Date: )?2026-12-11 · (Deliverable|Target)[^\n]*|Evidence tags per [^\n]*)\*?[ \t]*$\n?", "", md)
    md = re.sub(r"(?m)^Version 1\.0 · 2026-12-11 · Technical research only[^\n]*\n?", "", md)
    md = re.sub(r"(?m)^Version 1\.0 · 2026-12-11 · Lead:[^\n]*\n[^\n]*?R3c\)\.[ \t]*", "", md, count=1)
    md = re.sub(r"(?m)^Version 1\.0 · 2026-12-11\.?[ \t]*\n?", "", md, count=1)
    return md

FENCE = re.compile(r"```(\w*)\n(.*?)```", re.S)
URL = r"https?://[^\s`<>)\]|]+[^\s`<>)\]|.,;:'\"]"


# ---------------------------------------------------------------- mermaid -> pdf
def render_diagrams(sources):
    DIA.mkdir(parents=True, exist_ok=True)
    todo = {h: s for h, s in sources.items() if not (DIA / f"{h}.pdf").exists()}
    if not todo:
        return
    variants = {}
    for h, src in todo.items():
        variants[f"{h}v0"] = src
        if re.match(r"\s*flowchart LR", src):
            variants[f"{h}v1"] = re.sub(r"flowchart LR", "flowchart TB", src, count=1)
        if re.match(r"\s*flowchart TB", src):
            variants[f"{h}v1"] = re.sub(r"flowchart TB", "flowchart LR", src, count=1)
        if re.match(r"\s*erDiagram", src):
            variants[f"{h}v1"] = re.sub(r"erDiagram", "erDiagram\n  direction LR", src, count=1)
            variants[f"{h}v2"] = re.sub(r"erDiagram", "erDiagram\n  direction TB", src, count=1)
    blocks = "".join(f'<div class="d" id="d{k}"><pre class="mermaid">{html.escape(v)}</pre></div>' for k, v in variants.items())
    page = f"""<!doctype html><html><head><meta charset="utf-8"><style>
body{{margin:0;font-family:"Avenir Next","Helvetica Neue",Arial,sans-serif}} .d{{display:inline-block;padding:4px}}
</style></head><body>{blocks}
<script src="https://cdn.jsdelivr.net/npm/mermaid@11.6.0/dist/mermaid.min.js"></script><script>
mermaid.initialize({{startOnLoad:false, theme:"base", securityLevel:"strict",
  themeVariables:{{fontFamily:'"Avenir Next","Helvetica Neue",Arial,sans-serif', fontSize:"16px",
    primaryColor:"#f4f4f2", primaryBorderColor:"#4a4d52", primaryTextColor:"#1f2329", lineColor:"#4a4d52",
    secondaryColor:"#f4f4f2", tertiaryColor:"#ffffff", clusterBkg:"#fafaf9", clusterBorder:"#b9bcc1",
    actorBkg:"#f4f4f2", actorBorder:"#4a4d52", noteBkgColor:"#f7f6f1", noteBorderColor:"#b9bcc1",
    edgeLabelBackground:"#ffffff", labelBackground:"#ffffff", signalColor:"#4a4d52", signalTextColor:"#1f2329"}},
  flowchart:{{curve:"basis", padding:8, nodeSpacing:28, rankSpacing:38, wrappingWidth:170}},
  sequence:{{mirrorActors:false, wrap:true, width:150, actorMargin:46, messageMargin:16, boxMargin:6, noteMargin:6,
    messageFontSize:16, actorFontSize:16, noteFontSize:15, height:44}}, er:{{fontSize:15, minEntityWidth:80, entityPadding:8}}}});
(async()=>{{ for (const d of document.querySelectorAll(".d")) {{
  const pre=d.querySelector("pre");
  try {{ const r=await mermaid.render("s"+d.id, pre.textContent); d.innerHTML=r.svg;
        const svg=d.querySelector("svg"); const b=svg.getBoundingClientRect();
        d.dataset.w=Math.ceil(b.width); d.dataset.h=Math.ceil(b.height); }}
  catch(e) {{ d.dataset.err=String(e.message||e).slice(0,200); }} }}
  document.body.dataset.done="1"; }})();
</script></body></html>"""
    probe = GEN / "diagrams-probe.html"
    probe.write_text(page)
    dom = subprocess.run([CHROME, "--headless=new", "--virtual-time-budget=40000", "--dump-dom", probe.as_uri()],
                         capture_output=True, text=True, timeout=240).stdout
    starts = {m.group(1): m.start() for m in re.finditer(r'<div class="d" id="d(\w+)"', dom)}
    order = sorted(starts.values()) + [dom.find("<script", max(starts.values()) if starts else 0)]
    def measure(k):
        a = starts[k]
        chunk = dom[a: min(x for x in order if x > a)]
        if "data-err" in chunk[: chunk.index(">")]:
            return None
        svg = chunk[chunk.index("<svg"): chunk.rindex("</svg>") + 6]
        vb = [float(x) for x in re.search(r'viewBox="([^"]+)"', svg).group(1).split()]
        return vb[2], vb[3]
    for h in todo:
        cands = [k for k in variants if k.startswith(h) and k in starts]
        if not cands:
            sys.exit(f"diagram {h}: not found in rendered DOM")
        def score(k):
            m = measure(k)
            if not m:
                return (0, 0)
            w, hh = m
            sc = min(MAXW / w, MAXH / hh, 0.2646 * 0.8)
            font = 16 * sc * 2.835
            # prefer layouts that keep labels at 6 pt or more, then the one that prints shortest
            return (1, -hh * sc) if font >= 5.5 else (0, sc)
        best = max(cands, key=score)
        a = starts[best]
        b = min(x for x in order if x > a)
        chunk = dom[a:b]
        attrs = chunk[: chunk.index(">")]
        if "data-err" in attrs:
            sys.exit(f"diagram {h}: {html.unescape(re.search(r'data-err=\"([^\"]*)', attrs).group(1))}")
        svg = chunk[chunk.index("<svg"): chunk.rindex("</svg>") + 6]
        vb = [float(x) for x in re.search(r'viewBox="([^"]+)"', svg).group(1).split()]
        w, hh = int(vb[2]) + 10, int(vb[3]) + 10
        svg = re.sub(r'^<svg([^>]*?)\swidth="100%"', rf'<svg\1 width="{int(vb[2])}" height="{int(vb[3])}"', svg, count=1)
        svg = re.sub(r'^(<svg[^>]*?)\sstyle="max-width:[^"]*"', r"\1", svg, count=1)
        dims = json.loads((DIA / "dims.json").read_text()) if (DIA / "dims.json").exists() else {}
        dims[h] = [w, hh]
        (DIA / "dims.json").write_text(json.dumps(dims))
        one = GEN / f"diagram-{h}.html"
        one.write_text(f'<!doctype html><html><head><meta charset="utf-8"><style>@page{{size:{w}px {hh}px;margin:0}}'
                       f'html,body{{margin:0;padding:0;overflow:hidden}} body{{padding:4px;font-family:"Avenir Next","Helvetica Neue",Arial,sans-serif}}'
                       f'</style></head><body>{svg}</body></html>')
        subprocess.run([CHROME, "--headless=new", "--no-pdf-header-footer", f"--print-to-pdf={DIA / (h + '.pdf')}",
                        one.as_uri()], capture_output=True, timeout=120, check=True)


# ---------------------------------------------------------------- markdown transforms
def split_cells(line):
    s = line.strip()
    s = s[1:] if s.startswith("|") else s
    s = s[:-1] if s.endswith("|") and not s.endswith("\\|") else s
    return [c.strip() for c in re.split(r"(?<!\\)\|", s)]


def plain_len(c):
    c = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", c)
    c = re.sub(r"⟦R:\d+⟧", "[0]", c)
    return len(re.sub(r"[`*_]", "", c))


def tables_to_cards(md):
    """Tables with many columns read badly on a portrait page; render each row as a two-column entry card."""
    lines, out, i = md.split("\n"), [], 0
    while i < len(lines):
        if (lines[i].lstrip().startswith("|") and i + 1 < len(lines)
                and re.match(r"^\s*\|?\s*:?-{3,}", lines[i + 1])):
            hdr = split_cells(lines[i])
            j, body = i + 2, []
            while j < len(lines) and lines[j].lstrip().startswith("|"):
                body.append(split_cells(lines[j]))
                j += 1
            if len(hdr) >= CARD_MIN_COLS:
                for row in body:
                    row = (row + [""] * len(hdr))[: len(hdr)]
                    out += [f"| ⟦CARD⟧{row[0]} | {row[1]} |", "|---|---|"]
                    out += [f"| {re.sub(r'[*]', '', hdr[k])} | {row[k]} |" for k in range(2, len(hdr)) if row[k]]
                    out.append("")
            else:
                out += lines[i:j]
            i = j
        else:
            out.append(lines[i])
            i += 1
    return "\n".join(out)


def resolve_reference_links(md):
    """[text][id] with a later "[id]: url" definition becomes an inline link."""
    defs = dict(re.findall(r"(?m)^\s{0,3}\[([^\]]+)\]:\s*<?(\S+?)>?\s*$", md))
    if not defs:
        return md
    md = re.sub(r"(?m)^\s{0,3}\[([^\]]+)\]:\s*\S+\s*$\n?", "", md)
    md = re.sub(r"\[([^\]]+)\]\[([^\]]*)\]", lambda m: f"[{m.group(1)}]({defs.get(m.group(2) or m.group(1), '#')})", md)
    return md


def transform(md, doc_id, diagram_sources):
    md = normalise_opening(md)
    md = resolve_reference_links(md)
    md = re.sub(r"(?m)^> \*\*Provenance\.\*\*[^\n]*(\n>[^\n]*)*\n?", "", md)
    # 1. diagrams -> images, protecting other code fences
    fences = {}

    def fence(m):
        lang, body = m.group(1), m.group(2)
        if lang == "mermaid":
            body = re.sub(r'\\n', "<br/>", body)
            h = hashlib.sha1(body.encode()).hexdigest()[:12]
            diagram_sources[h] = body
            heads = re.findall(r"(?m)^#{2,4} (.+)$", md[: m.start()])
            cap = re.sub(r"^[\d.]+\s*", "", heads[-1]).strip() if heads else "Diagram"
            before = [l.strip() for l in md[: m.start()].rstrip().split("\n")[-3:] if l.strip()]
            lead = before[-1] if before else ""
            if lead.endswith(":") and len(lead) < 90 and not lead.startswith("#"):
                part = re.split(r"(?<=\.)\s+", lead[:-1])[-1].strip()
                cap = f"{cap}: {part[0].lower() + part[1:]}" if part else cap
            return f"\n![{cap}](/typeset/diagrams/{h}.pdf)\n"
        key = f"⟦FENCE{len(fences)}⟧"
        fences[key] = m.group(0)
        return key

    md = FENCE.sub(fence, md)
    # 2. raw URLs -> numbered sources (links with readable text stay links)
    refs = {}

    def ref(url):
        n = refs.setdefault(url, len(refs) + 1)
        return f"⟦R:{n}⟧"

    links = {}

    def keep_link(m):
        text, url = m.group(1), m.group(2)
        if re.fullmatch(URL, text.strip("`")):
            return ref(url)
        if not re.match(r"https?://|#", url):
            mm = re.search(r"(?:^|/)(\d\d)-[\w-]+\.md", url)
            if not mm:
                return text
            url = f"#chapter-{mm.group(1)}"
        key = f"⟦L{len(links)}⟧"
        links[key] = f"[{text}]({url})"
        return key

    md = re.sub(r"(?<!!)\[([^\]]+)\]\(([^)\s]+)\)", keep_link, md)
    md = re.sub(rf"\(\s*`({URL})`\s*\)", lambda m: ref(m.group(1)), md)
    md = re.sub(rf"`({URL})`", lambda m: ref(m.group(1)), md)
    md = re.sub(rf"(?<![\w/])({URL})", lambda m: ref(m.group(1)), md)
    for k, v in links.items():
        md = md.replace(k, v)
    # 3. wide tables -> cards
    md = tables_to_cards(md)
    for k, v in fences.items():
        md = md.replace(k, v)
    if refs:
        md += "\n\n⟦SOURCES⟧\n\n" + "\n\n".join(f"⟦SRC:{n}:{u.encode().hex()}⟧" for u, n in refs.items()) + "\n"
    return md, refs


# ---------------------------------------------------------------- typst post-processing
def md_tables(md):
    lines, res = md.split("\n"), []
    for i, l in enumerate(lines):
        if l.lstrip().startswith("|") and i + 1 < len(lines) and re.match(r"^\s*\|?\s*:?-{3,}", lines[i + 1]) \
                and not (i > 0 and lines[i - 1].lstrip().startswith("|")):
            rows, j = [split_cells(l)], i + 2
            while j < len(lines) and lines[j].lstrip().startswith("|"):
                rows.append(split_cells(lines[j]))
                j += 1
            res.append(rows)
    return res


def widths(rows, avail_chars=88):
    """Column widths in %: every column gets at least its longest word, the rest is shared by content volume."""
    n = len(rows[0])
    cols = [[(r[k] if k < len(r) else "") for r in rows] for k in range(n)]
    def words(c):
        c = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", c)
        return re.findall(r"[^\s/]+", re.sub(r"[`*_]", "", c))
    minw = [max([len(w) for c in col for w in words(c)] + [4]) + 1.5 for col in cols]
    minw = [min(m, 26) for m in minw]
    lens = [sorted(plain_len(c) for c in col) for col in cols]
    vol = [max(l[int(0.8 * (len(l) - 1))], 4) ** 0.8 for l in lens]
    tight = sum(minw) > avail_chars
    spare = max(avail_chars - sum(minw), 0)
    w = [m + spare * v / sum(vol) for m, v in zip(minw, vol)]
    tot = sum(w)
    return ", ".join(f"{x / tot * 100:.1f}%" for x in w), tight


TAGS = r"V-mirror|V-live|S-live|V/E|S/V|V/Q|V|S|E|A|P|X|Q"


def postprocess(typ, md, doc_id):
    tables = md_tables(md)
    blocks = list(re.finditer(r"#figure\(\n  align\(center\)\[#table\(\n(.*?)\n  \)\]\n  , kind: table\n  \)", typ, re.S))
    if len(blocks) != len(tables):
        sys.exit(f"{doc_id}: {len(blocks)} typst tables vs {len(tables)} markdown tables")
    out, pos = [], 0
    for b, rows in zip(blocks, tables):
        inner = b.group(1)
        inner = re.sub(r"^\s*columns: [^\n]*\n", "", inner, count=1)
        inner = re.sub(r"^\s*align: [^\n]*\n", "", inner, count=1)
        card = "⟦CARD⟧" in inner
        matrix = "⟦MATRIX⟧" in inner
        inner = inner.replace("⟦CARD⟧", "").replace("⟦MATRIX⟧", "")
        body = [c for r in rows[1:] for c in r[1:]]
        yn = sum(1 for c in body if re.match(r"\s*(Yes|Partial|No|\?)\b", re.sub(r"[*`]", "", c)))
        matrix = matrix or (len(rows[0]) >= 4 and body and yn / len(body) >= 0.7)
        fn = "card" if card else "mtx" if matrix else "tbl"
        n = len(rows[0])
        tight = False
        if card:
            cols = "28%, 72%"
        elif matrix:
            first = 34 if n <= 6 else 26
            cols = f"{first}%, " + ", ".join([f"{(100 - first) / (n - 1):.2f}%"] * (n - 1))
        else:
            cols, tight = widths(rows)
        out.append(typ[pos:b.start()])
        extra = ", zebra: true" if (fn == "tbl" and len(rows) - 1 >= 8) else ""
        extra += ", tight: true" if tight else ""
        extra += ", rotated: true" if (fn == "mtx" and n >= 7) else ""
        out.append(f"#{fn}(columns: ({cols}){extra},\n{inner}\n)")
        pos = b.end()
    out.append(typ[pos:])
    typ = "".join(out)
    # evidence tags
    typ = re.sub(rf"`\[({TAGS})\]`", lambda m: f'#tg("{m.group(1)}")', typ)
    typ = re.sub(rf"\\\[({TAGS})\\\]", lambda m: f'#tg("{m.group(1)}")', typ)
    # sources
    typ = re.sub(r"⟦R:(\d+)⟧", lambda m: f'#srcref("{doc_id}", {m.group(1)})', typ)
    typ = re.sub(r"⟦SRC:(\d+):([0-9a-f]+)⟧", lambda m: f'#srcitem("{doc_id}", {m.group(1)}, {json.dumps(bytes.fromhex(m.group(2)).decode())})', typ)
    # chapter label + control block on the first heading
    drafted, reviewed = CHAPTERS.get(doc_id, (LEAD, ""))
    ctl = f'#control(status: "Final", version: "1.0", date: "2026-12-11", drafted: "{drafted}", reviewed: "{reviewed}")'
    typ = re.sub(r"^(= [^\n]*\n)<[^>\n]+>", lambda m: m.group(1) + f"<chapter-{doc_id}>", typ, count=1, flags=re.M)
    typ = typ.replace("⟦SOURCES⟧", "#sources-heading()")
    # diagrams: numbered figures, natural size scaled, capped, and shrunk to fit the space left on the page
    def fig(m):
        h, cap = m.group(1), m.group(2)
        w, hh = DIMS[h]
        width_mm = min(MAXW, w * 0.2646 * 0.8, MAXH * w / hh)
        font_pt = 16 * (width_mm / w) * 2.835
        minr = min(1.0, max(0.55, 5.0 / font_pt))
        return (f'#figmark("{h}")\n#figure(fitimg("/typeset/diagrams/{h}.pdf", {width_mm:.1f}, {width_mm * hh / w:.1f}, "{h}", {minr:.2f}),'
                f' caption: [{cap}])\n#figprobe("{h}")')
    typ = re.sub(r'#box\(image\("/typeset/diagrams/(\w+)\.pdf", alt: "([^"]*)"\)\)', fig, typ)
    # the paragraph right before a diagram sticks to it, and headings stick to that paragraph,
    # so heading, lead-in and diagram always land on the same page
    def glue(m):
        lines = m.group(1).split("\n")
        cut = 0
        for i, l in enumerate(lines):
            if l.startswith("=") or (l.startswith("<") and l.rstrip().endswith(">")):
                cut = i + 1
        head, para = lines[:cut], "\n".join(lines[cut:])
        if not para.strip() or re.match(r"\s*(#tbl|#mtx|#card|- |\+ |#figure|#block|\d+\. )", para):
            return m.group(0)
        return "\n".join(head + [f"#block(sticky: true)[{para}]"]) + "\n\n#figmark("
    typ = re.sub(r"(?ms)(?<=\n\n)((?:(?!\n\n).)+)\n\n#figmark\(", glue, typ)
    typ = anchor_marks(typ)
    # let long inline code break at separators
    typ = re.sub(r"`([^`\n]*)`", lambda m: "`" + (re.sub(r"([/_.:=,(-])", "\\1\u200b", m.group(1)) if len(m.group(1)) >= 12 else m.group(1)) + "`", typ)
    return typ


FIG_BLOCK = re.compile(r'#figmark\("(\w+)"\)\n#figure\(.*?\n#figprobe\("\1"\)\n?', re.S)


def anchor_marks(typ):
    """Move each figure's space marker to the end of the last text line before its heading group, so it stays on the
    page where the text ends, and tell fitimg how much room the heading and lead-in need (pre, in mm)."""
    chunks = re.split(r"\n\s*\n", typ)
    for i, c in enumerate(chunks):
        m = re.match(r'#figmark\("(\w+)"\)', c)
        if not m or i < 2:
            continue
        fid, group, prev = m.group(1), chunks[i - 1], chunks[i - 2]
        if not ("#block(sticky: true)" in group or group.lstrip().startswith("=")):
            continue
        last = prev.rstrip().split("\n")[-1]
        if not last or re.search(r"[)\]]\s*$", last) and last.lstrip().startswith(("#", ")", "]")) or last.startswith(("=", "<", "#figprobe")):
            continue
        heads = [l for l in group.split("\n") if l.startswith("=")]
        text = re.sub(r"#block\(sticky: true\)\[|\]$", "", "\n".join(l for l in group.split("\n") if not l.startswith(("=", "<"))))
        pre = sum(19 if h.startswith("== ") else 15 for h in heads) + 7.5 * (1 + len(text) // 90) + 4
        chunks[i - 2] = prev.rstrip() + f'#metadata("{fid}")<mark-{fid}>'
        chunks[i] = re.sub(r'#figmark\("\w+"\)\n', "", c, count=1)
        chunks[i] = re.sub(rf'(fitimg\("/typeset/diagrams/{fid}\.pdf",[^)]*?)\)', rf"\1, pre: {pre:.0f})", chunks[i], count=1)
    return "\n\n".join(chunks)


def compile_pdf():
    return subprocess.run(["typst", "compile", "--root", str(ROOT), str(GEN / "main.typ"), str(OUT)],
                          capture_output=True, text=True)


def move_figure(typ, fid, steps):
    """Move a figure block `steps` blank-line-separated blocks further down the same chapter."""
    m = next((m for m in FIG_BLOCK.finditer(typ) if m.group(1) == fid), None)
    if not m:
        return typ
    block, rest = m.group(0).strip("\n"), typ[m.end():]
    chunks = re.split(r"\n\s*\n", rest)
    k = min(steps, max(len(chunks) - 1, 0))
    moved = "\n\n".join(chunks[:k + 1][: k]) if k else ""
    tail = "\n\n".join(chunks[k:])
    head = typ[: m.start()]
    return head + (moved + "\n\n" if moved else "") + block + "\n\n" + tail


def blank_pages(threshold=0.22):
    """Pages whose body ends more than `threshold` of the text area before the footer."""
    tmp = GEN / "blank"
    if tmp.exists():
        for f in tmp.iterdir():
            f.unlink()
    tmp.mkdir(exist_ok=True)
    subprocess.run(["pdftoppm", "-r", "16", "-gray", str(OUT), str(tmp / "p")], check=True)
    out = {}
    for f in sorted(tmp.glob("p-*.pgm")):
        n = int(f.stem.split("-")[1])
        h = int(subprocess.run(["magick", str(f), "-format", "%h", "info:"], capture_output=True, text=True).stdout)
        top, body = h * 25 // 297, h * (297 - 25 - 24) // 297
        g = subprocess.run(["magick", str(f), "-crop", f"x{body}+0+{top}", "+repage", "-threshold", "90%", "-negate",
                            "-trim", "-format", "%@", "info:"], capture_output=True, text=True).stdout
        m = re.match(r"(\d+)x(\d+)\+(\d+)\+(\d+)", g)
        empty = 1.0 if not m else (body - (int(m.group(4)) + int(m.group(2)))) / body
        out[n] = empty
    last = max(out) if out else 0
    return {n for n, e in out.items() if e > threshold and n != last}


def defer_figures(max_passes=6):
    """LaTeX-style: a diagram that leaves a gap on the page before it is moved after the following block(s)."""
    originals = {p: p.read_text() for p in GEN.glob("[01][0-9].typ")}
    steps = {}
    r = compile_pdf()
    for _ in range(max_passes):
        if r.returncode:
            return r
        q = subprocess.run(["typst", "query", "--root", str(ROOT), str(GEN / "main.typ"), "<figpos>", "--field", "value"],
                           capture_output=True, text=True)
        try:
            figs = json.loads(q.stdout)
        except ValueError:
            return r
        gaps = blank_pages()
        cand = [f["id"] for f in figs if (f["fig"] - 1) in gaps and steps.get(f["id"], 0) < 6]
        if not cand:
            break
        for f in cand:
            steps[f] = steps.get(f, 0) + 1
        for p, txt in originals.items():
            for f, k in steps.items():
                if f in txt:
                    txt = move_figure(txt, f, k)
            p.write_text(txt)
        r = compile_pdf()
    print("figures moved:", steps, "| remaining gap pages:", sorted(blank_pages()) if not r.returncode else "n/a")
    return r


def main():
    GEN.mkdir(parents=True, exist_ok=True)
    diagram_sources, prepared = {}, []
    for d in DOCS:
        doc_id = d.name[:2]
        md, refs = transform(d.read_text(), doc_id, diagram_sources)
        prepared.append((doc_id, md))
    render_diagrams(diagram_sources)
    DIMS.update(json.loads((DIA / "dims.json").read_text()))
    includes = []
    for doc_id, md in prepared:
        src = GEN / f"{doc_id}.md"
        src.write_text(md)
        typ = subprocess.run(["pandoc", "-f", "gfm", "-t", "typst", "--columns=1000", "--wrap=none", str(src)],
                             capture_output=True, text=True, check=True).stdout
        (GEN / f"{doc_id}.typ").write_text('#import "/typeset/template.typ": *\n' + postprocess(typ, md, doc_id))
        includes.append(f'#include "/typeset/gen/{doc_id}.typ"')
    front = (T / "front.typ").read_text()
    (GEN / "main.typ").write_text('#import "/typeset/template.typ": *\n#show: report\n' + front + "\n" + "\n".join(includes) + "\n")
    r = compile_pdf()
    print(r.stderr[-3000:] if r.returncode else f"pdf: {OUT}")
    return r.returncode


if __name__ == "__main__":
    sys.exit(main())
