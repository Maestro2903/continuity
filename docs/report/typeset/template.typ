// Report template for the creative-collaboration research knowledge base.
// Book structure: title page, document control, contents (roman numbers), chapters (arabic numbers).

#let ink = rgb("#1f2329")
#let muted = rgb("#5f6773")
#let accent = rgb("#1f2329")  // headings and rules stay near-black, as in Eisvogel and book-style reports
#let rule = rgb("#d3d8de")
#let head-fill = rgb("#eef1f5")
#let soft = rgb("#f6f7f9")

#let serif = ("Charter", "Georgia")
#let sans = ("Avenir Next", "Helvetica Neue")
#let cond = ("Avenir Next",)  // used with stretch: 75% (Avenir Next Condensed)
#let mono = ("Menlo",)

#let doc-title = [ProjectContinuity for Linux]
#let ai-note = [Shreeshanth R · github.com/Maestro2903/continuity]
#let doc-subtitle = [Developer report: architecture, security, setup and test results]

// ------------------------------------------------------------------ inline helpers
#let tag-colours = (V: muted, S: muted, E: muted, A: muted, P: muted, X: muted, Q: muted)
#let tg(t) = {
  let c = rgb("#7a7f87")
  text(font: sans, size: 0.7em, fill: c, weight: "semibold", tracking: 0.02em)[\[#t\]]
}
#let srcref(doc, n) = super(typographic: false, size: 0.7em,
  link(label("src-" + doc + "-" + str(n)), text(fill: muted, font: sans, weight: "medium")[#n]))
#let srcitem(doc, n, url) = [#block(above: 0.25em, below: 0.25em, breakable: false,
  grid(columns: (1.8em, 1fr), column-gutter: 0.3em,
    text(fill: muted)[#n.],
    link(url, text(fill: ink, url.replace(regex("^https?://"), "").replace("/", "/\u{200B}")))
  ))#label("src-" + doc + "-" + str(n))]

#let horizontalrule = v(0.4em)

// ------------------------------------------------------------------ tables
// Booktabs-style tables (as in the Eisvogel pandoc template): heavy rule above the header, thin rule below it,
// heavy rule at the end, no vertical lines, no header band, document serif in the cells, row tint only on long tables.
#let tbl(columns: auto, zebra: false, tight: false, ..args) = {
  set text(font: serif, size: if tight { 8.4pt } else { 9.3pt }, hyphenate: false)
  set par(justify: false, leading: 0.52em, spacing: 0.5em)
  set strong(delta: 300)
  show table.cell.where(y: 0): set text(weight: "bold")
  show raw: set text(size: 0.9em)
  set table.hline(stroke: 0.5pt + ink)
  block(width: 100%, above: 1.1em, below: 1.3em, breakable: true,
    table(columns: columns, inset: (x: 5pt, y: 4.6pt),
      stroke: (x, y) => (top: if y == 0 { 0.9pt + ink } else { none }),
      fill: (x, y) => if zebra and y > 0 and calc.even(y) { rgb("#f5f5f2") },
      ..args, table.hline(stroke: 0.9pt + ink)))
}
// Compatibility matrix in the style of MDN / caniuse tables: rotated capability headers, short centred answers.
#let mtx(columns: auto, rotated: false, ..args) = {
  set text(font: serif, size: 9pt, hyphenate: false)
  set par(justify: false, leading: 0.5em)
  show table.cell.where(y: 0): set text(font: sans, size: 7.8pt, weight: "semibold")
  show table.cell.where(y: 0): it => if rotated and it.x >= 1 { rotate(-90deg, reflow: true, it) } else { it }
  show "No": set text(fill: rgb("#9a9ea5"))
  show "?": set text(fill: rgb("#9a9ea5"))
  set table.hline(stroke: 0.5pt + ink)
  block(width: 100%, above: 1.1em, below: 1.3em, breakable: true,
    table(columns: columns, inset: (x: 3.5pt, y: 3.6pt),
      align: (x, y) => if y == 0 { (if x >= 1 { center } else { left }) + bottom } else if x >= 1 { center + horizon } else { left + horizon },
      stroke: (x, y) => (top: if y == 0 { 0.9pt + ink } else { none }),
      fill: (x, y) => if y > 0 and calc.even(y) { rgb("#f5f5f2") },
      ..args, table.hline(stroke: 0.9pt + ink)))
}

#let card(columns: auto, ..args) = {
  set text(font: sans, size: 8.8pt, hyphenate: false)
  set par(justify: false, leading: 0.58em, spacing: 0.55em)
  set strong(delta: 200)
  show table.cell.where(y: 0, x: 0): set text(font: sans, size: 9pt, weight: "semibold", fill: accent)
  show table.cell.where(y: 0, x: 1): set text(font: serif, size: 8.8pt, style: "italic", fill: ink)
  show table.cell.where(x: 0): set text(font: sans, size: 7.4pt, weight: "medium", fill: muted)
  show raw: set text(size: 0.95em)
  block(width: 100%, above: 0.7em, below: 0.7em, breakable: true,
    stroke: (left: 1.6pt + accent), inset: (left: 5pt),
    table(columns: columns, inset: (x: 4pt, y: 2.6pt), stroke: none,
      fill: (x, y) => if y == 0 { soft }, ..args))
}

// ------------------------------------------------------------------ chapter control block
#let control(status: "", version: "", drafted: "", reviewed: "", date: "") = {
  set text(font: sans, size: 8.6pt, fill: muted)
  set strong(delta: 100)
  block(width: 100%, above: 0.4em, below: 1.4em, inset: (y: 5pt), stroke: (top: 0.4pt + rule, bottom: 0.4pt + rule),
    grid(columns: (auto, 1fr, auto, 1fr), column-gutter: 8pt, row-gutter: 4pt,
      [*Status*], [#status · v#version · #date],
      [*Drafted by*], [#drafted],
      [*Reviewed by*], grid.cell(colspan: 3)[#reviewed]))
}

// ------------------------------------------------------------------ main show rule
#let report(body) = {
  set document(title: "ProjectContinuity for Linux: Developer Report", author: "Shreeshanth R")
  set page(paper: "a4", margin: (top: 25mm, bottom: 23mm, x: 23mm),
    header: context {
      let p = here().page()
      let chapters = query(heading.where(level: 1)).filter(h => h.has("label") and str(h.label).starts-with("chapter-"))
      let before = chapters.filter(h => h.location().page() <= p)
      if before.len() == 0 { return }
      set text(font: sans, size: 7.4pt, fill: muted)
      grid(columns: (1fr, auto), align(left, before.last().body), align(right)[ProjectContinuity for Linux · Developer report])
      v(-3pt)
      line(length: 100%, stroke: 0.4pt + rule)
    },
    footer: context {
      let n = here().page-numbering()
      set text(font: sans, size: 7.6pt, fill: muted)
      grid(columns: (1fr, auto), align(left, emph(ai-note)),
        align(right, if n != none { text(size: 8pt, counter(page).display(n)) }))
    })
  set text(font: serif, size: 10.6pt, fill: ink, lang: "en", hyphenate: false)
  set par(justify: true, leading: 0.7em, spacing: 1.05em)
  set list(indent: 0.4em, body-indent: 0.5em, spacing: 0.55em)
  set enum(indent: 0.4em, body-indent: 0.5em, spacing: 0.55em)
  show link: set text(fill: ink)
  show link: it => if type(it.dest) == str { underline(stroke: 0.45pt + rgb("#9a9ea5"), offset: 1.8pt, it) } else { it }
  show raw: set text(font: mono, size: 0.82em)
  show raw.where(block: true): it => block(width: 100%, fill: soft, inset: (x: 9pt, y: 7pt), radius: 2.5pt,
    stroke: 0.4pt + rule, text(size: 8.4pt, it))
  show quote.where(block: true): it => block(width: 100%, fill: soft, stroke: (left: 2pt + accent),
    inset: (x: 10pt, y: 8pt), above: 0.9em, below: 1.1em, text(font: sans, size: 9.2pt, fill: ink, it.body))

  show heading: set text(font: sans, fill: ink)
  show heading: set par(justify: false)
  show heading.where(level: 1): it => block(above: 2.4em, below: 0.9em, sticky: true, width: 100%,
    stroke: (top: 0.9pt + ink), inset: (top: 9pt),
    text(size: 21pt, weight: "semibold", fill: ink, it.body))
  show heading.where(level: 2): it => block(above: 1.6em, below: 0.65em, sticky: true,
    text(size: 14pt, weight: "semibold", fill: accent, it.body))
  show heading.where(level: 3): it => block(above: 1.25em, below: 0.5em, sticky: true,
    text(size: 11.6pt, weight: "semibold", it.body))
  show heading.where(level: 4): it => block(above: 1em, below: 0.4em, sticky: true,
    text(size: 10.6pt, weight: "semibold", fill: muted, it.body))

  set figure(gap: 0.7em)
  show figure.caption: set text(font: sans, size: 8pt, fill: muted)
  set figure(placement: none)
  show figure.where(kind: image): set block(above: 1.1em, below: 1.2em)
  body
}

// ------------------------------------------------------------------ front matter
#let title-page(abstract) = page(header: none, footer: none, margin: (x: 24mm, top: 34mm, bottom: 26mm))[
  #set par(justify: false)
  #set text(hyphenate: false)
  #text(font: sans, size: 9pt, weight: "medium", fill: muted, tracking: 0.08em)[DEVELOPER REPORT · 2026-12-11]
  #v(10mm)
  #text(font: sans, size: 30pt, weight: "semibold", fill: ink)[#doc-title]
  #v(3mm)
  #text(font: sans, size: 15pt, fill: muted)[#doc-subtitle]
  #v(12mm)
  #line(length: 38mm, stroke: 1.2pt + accent)
  #v(8mm)
  #block(width: 128mm, par(justify: true, text(size: 10.5pt, abstract)))
  #v(1fr)
  #text(font: sans, size: 8pt, fill: muted, emph(ai-note))
]

#let sources-heading() = {
  v(0.6em)
  heading(level: 2, outlined: false)[Sources]
}

// Diagram that shrinks (down to 75 %) to fit the space left on the page instead of leaving a gap.
// A zero-height marker placed just before the figure records where the text ended.
#let figmark(id) = [#metadata(id)#label("mark-" + id)]
#let fitimg(path, w, h, id, minr, pre: 0) = context {
  let y = locate(label("mark-" + id)).position().y
  let avail = 297mm - 23mm - y - 21mm - pre * 1mm
  let want = h * 1mm
  if avail >= want { image(path, width: w * 1mm) }
  else if avail >= want * minr { image(path, height: avail) }
  else { image(path, width: w * 1mm) }
}

// Records where a diagram's marker and the diagram itself ended up, so the build can move diagrams that jump a page.
#let figprobe(id) = context [#metadata((id: id, mark: locate(label("mark-" + id)).page(), fig: here().page()))<figpos>]
