#title-page[
  A Linux client that gives an Android phone the continuity features of a Googlebook: phone apps in their own
  desktop windows, QR pairing, file and clipboard exchange, and a roadmap for notifications, calls and hotspot.
  Covers what was learned about Googlebook OS and Android 14 to 17, the architecture, the security fixes, the setup
  for a Xiaomi phone and a Linux Mint laptop, the test results, and the work still open.
]

#set page(numbering: "i")
#counter(page).update(1)

#let front-head(t) = block(above: 0pt, below: 0.9em, text(font: sans, size: 17pt, weight: "semibold", fill: ink, t))

#{
  show outline.entry.where(level: 1): it => {
    set text(font: sans, weight: "semibold", size: 9.6pt)
    block(above: 0.9em, it)
  }
  show outline.entry.where(level: 2): set text(size: 8.8pt)
  outline(title: front-head[Contents], depth: 2, indent: 1.2em)
}


#v(1.4em)
#block(sticky: true, below: 0.7em, text(font: sans, size: 13pt, weight: "semibold", fill: ink)[How to read this report])

#block(sticky: true, below: 0.5em, text(font: sans, size: 10.5pt, weight: "semibold", fill: ink)[Evidence tags])
#tbl(columns: (12%, 88%),
  table.header([Tag], [Meaning]),
  [#tg("V")], [Verified on the test hardware: a Xiaomi 12 Pro on Android 15 and a Linux Mint 22.3 laptop, 2026-12-11.],
  [#tg("S")], [Read in source code (this repository or Android's AOSP) or in official documentation.],
  [#tg("E")], [Engineering conclusion reasoned from verified facts.],
  [#tg("A")], [Assumption that has not been checked yet.],
  [#tg("Q")], [Open question, with the check that would settle it.],
)

#v(0.6em)
#block(sticky: true, below: 0.5em, text(font: sans, size: 10.5pt, weight: "semibold", fill: ink)[How to read the sources])
#text(size: 9pt)[Superscript numbers point to the numbered source list at the end of each chapter. The code lives in the
private repository github.com/Maestro2903/continuity, branch `main`, commit `7b650b6`.]


#pagebreak()
#set page(numbering: "1")
#counter(page).update(1)
