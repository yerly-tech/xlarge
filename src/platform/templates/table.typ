// The printed page: a title, its parts, and a line at the bottom.
//
// Everything on it arrives as data, so this file is the only place a decision
// about how a report looks is written down. The parts come in the order the
// document's layout puts them (spec 038) — what it says about itself, the
// table, what it comes to, a paragraph, who signs it — and a document with no
// layout of its own arrives as its heading, its table and its closing.
//
// `paper` is `a4` or `roll`. The roll is a till's receipt: 80 mm wide, and as
// long as the sale (spec 088). Anything else is A4, which is what every page
// was before a receipt asked.

#import sys: inputs

#let roll = inputs.paper == "roll"
// PDF pages appended after the document, in order. None, and the page is the
// one it was before a quote carried extra pages.
#let extras = inputs.at("extras", default: ())
// A payment QR under the totals. None, and the page is unchanged.
#let pay = inputs.at("qr", default: none)
#let cell-inset = if roll { (x: 2pt, y: 2pt) } else { (x: 6pt, y: 5pt) }
#let logo-height = if roll { 8mm } else { 1.4cm }
#let margin = if roll { 3mm } else { 2cm }

// Labels and values, two columns: what a document says about itself.
#let labelled(lines) = grid(
  columns: (auto, 1fr),
  column-gutter: 1em,
  row-gutter: 0.45em,
  ..lines.map(line => (text(weight: "bold", line.label), line.value)).flatten(),
)

// Several lines as typed: a string's own line breaks are kept.
#let as-typed(words) = words.split("\n").join(linebreak())

#let columns = inputs.columns
#let widths = columns.map(c => if c.numeric { auto } else { 1fr })

#let foot = context [
  #set text(size: if roll { 6pt } else { 8pt }, fill: luma(40%))
  #inputs.footer
  #h(1fr)
  #counter(page).display("1 / 1", both: true)
]

// A page that is not the document itself says so across every page: a layout
// drawn before it was saved.
#let across = if inputs.watermark != none {
  rotate(-40deg, text(
    size: if roll { 28pt } else { 64pt },
    weight: "bold",
    fill: luma(90%),
    inputs.watermark,
  ))
} else { none }

// How tall this is at the page's width. Asked inside a `context`.
#let tall(it) = measure(it, width: page.width - 2 * margin).height
// Whether something this tall stands on one page. The roll has no end.
#let fits(height) = roll or height <= page.height - 2 * margin
// Kept in one piece where a page can hold it. What may not break and is taller
// than its page runs off the paper, and nothing printed may be lost.
#let whole(it) = context block(breakable: not fits(tall(it)), it)

// The caption and the code. The last visible part owns them.
#let payment = whole[
  #v(0.8em)
  #if inputs.at("qr_label", default: none) != none [
    #text(weight: "bold", inputs.qr_label)
    #v(0.3em)
  ]
  #if pay != none [#image(bytes(pay), format: "svg", width: 3.2cm)]
]

#let parts = inputs.parts.filter(part => {
  if part.kind == "table" { true }
  else if part.kind == "text" { part.text.trim() != "" }
  else { part.lines.len() > 0 }
})

// The lines, ruled, under the columns.
#let ruled(..cells) = table(
  columns: widths,
  stroke: (x, y) => if y == 0 { (bottom: 0.6pt + black) } else { (bottom: 0.2pt + luma(80%)) },
  inset: cell-inset,
  align: (x, y) => if columns.at(x).numeric { right } else { left },
  ..columns.map(c => text(weight: "bold", c.label)),
  ..cells,
)
// How tall the last line is among the others: what it adds to them. A numeric
// column is as wide as its widest value, so those values stay; the others take
// what is left, and their words say nothing about the width.
#let last-line-height() = {
  let figures = inputs.rows.map(row => row.zip(columns).map(((cell, c)) => if c.numeric { cell } else { [] }))
  tall(ruled(..figures.flatten(), ..inputs.rows.last())) - tall(ruled(..figures.flatten()))
}

#let document = [
  // The workspace's own paper. A page prints without one rather than refusing
  // to print, so this asks whether there is a logo rather than assuming.
  #if inputs.logo != none [
    #align(right)[#image(bytes(inputs.logo), height: logo-height)]
    #v(0.2em)
  ]

  = #inputs.title

  // What other modules put in the screen's slots — a mark, a statement — a
  // line each, under the title. None, and nothing is printed here.
  #for mark in inputs.marks [
    #text(size: 8pt, mark)
    #linebreak()
  ]

  #for (i, part) in parts.enumerate() {
    // `paid`: the last line and the code are one, at the table's end.
    let body(paid: false) = if part.kind == "lines" [
      #v(0.2em)
      #labelled(part.lines)
      #v(0.4em)
    ] else if part.kind == "table" [
      #v(0.4em)
      #ruled(
        // A non-repeating footer keeps the final row and the code in one
        // table, with the same column widths as the preceding pages.
        ..if paid {
          (..inputs.rows.slice(0, -1).flatten(), table.footer(
            repeat: false,
            ..inputs.rows.last(),
            table.cell(colspan: columns.len(), stroke: none, inset: 0pt, align: left, payment),
          ))
        } else { inputs.rows.flatten() },
      )
      #if inputs.rows.len() == 0 [
        #v(1em)
        #align(center)[#text(fill: luma(50%))[—]]
      ]
    ] else if part.kind == "totals" [
      // What it comes to, under its lines: before tax, the tax, the total.
      #v(0.8em)
      #align(right)[
        #grid(
          columns: (auto, auto),
          column-gutter: 1.5em,
          row-gutter: 0.45em,
          align: (left, right),
          ..part.lines.map(line => (text(weight: "bold", line.label), line.value)).flatten(),
        )
      ]
    ] else if part.kind == "text" [
      #v(0.6em)
      #if part.label != none [
        #text(weight: "bold", part.label)
        #linebreak()
      ]
      #as-typed(part.text)
    ] else if part.kind == "signatures" [
      // Room to sign over each name.
      #v(1.6em)
      #grid(
        columns: (1fr,) * part.lines.len(),
        column-gutter: 2em,
        // `who`, not `line`: the name would hide the function that draws one.
        ..part.lines.map(who => stack(
          spacing: 0.5em,
          text(size: 8pt, fill: luma(40%), who.label),
          v(2.4em),
          line(length: 100%, stroke: 0.4pt),
          text(weight: "bold", who.value),
        )),
      )
    ]
    // The code stays with what stands before it where a page holds both.
    // Where none does, that part breaks over pages and the code follows it.
    if pay == none or i < parts.len() - 1 {
      body()
    } else if part.kind == "table" and inputs.rows.len() > 0 {
      context {
        let paid = fits(last-line-height() + tall(payment))
        body(paid: paid)
        if not paid { payment }
      }
    } else {
      whole[#body() #payment]
    }
  }

  #if parts.len() == 0 and pay != none [#payment]

  // Uploaded PDF pages, after the document, each of their pages in order.
  // An empty list adds no page.
  #if type(extras) == array [
    #for extra in extras [
      #for n in range(1, extra.pages + 1) [
        #pagebreak()
        #image(extra.bytes, format: "pdf", page: n, width: 100%, fit: "contain")
      ]
    ]
  ]
]

#if roll [
  #set page(width: 80mm, height: auto, margin: margin, footer: foot, background: across)
  #set text(size: 7pt)
  #document
] else [
  #set page(paper: "a4", margin: margin, footer: foot, background: across)
  #set text(size: 9pt)
  #document
]
