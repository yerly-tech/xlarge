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

// Everything from here to the document is asked inside a `context`: it
// measures, and what it measures depends on the page and on the letters.
#let room() = page.width - 2 * margin
#let bold(it) = text(weight: "bold", it)
#let wide(it) = measure(it).width
// What a column of words needs before its figures make room for it: its widest
// word, or five letters' height where a word is longer than that.
#let enough(size, words) = calc.min(5 * size, calc.max(0pt, ..words.map(wide)))
// Where the typesetter may break a word by itself: after a hyphen or a slash
// with a letter behind it, and between the letters of a script that puts no
// spaces between its words.
#let own-breaks = (
  (regex("([-‐–—/?!|])(\p{L})"), m => m.captures.at(0) + "\u{200b}" + m.captures.at(1)),
  (regex("[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}\p{Thai}\p{Lao}\p{Khmer}\p{Myanmar}]"), m => m.text + "\u{200b}"),
)

#let parts-of(word) = own-breaks.fold(word, (word, (at, with)) => word.replace(at, with)).split("\u{200b}")
#let split-words(cells) = cells.map(cell => cell.split(regex("[ \n]")).map(parts-of)).flatten()

// Words in a column this wide. A word wider than its column has nowhere to
// break and runs over what stands beside it, so it is broken where the column
// ends. Every other word is handed back as it came, and the page is the one it
// was. `look` is how the words are drawn, since that is how wide they are.
#let held(words, width, size: none, look: it => it) = {
  // No letter is wider than this, so most cells are not measured at all.
  let widest = 1.2 * (if size == none { text.size } else { size })
  let fits(part) = part.len() * widest <= width or wide(look(part)) <= width
  let breaks(word) = parts-of(word).all(fits)
  if words.len() * widest <= width { return words }
  let whole-word(word) = fits(word) or breaks(word)
  if words.split(regex("[ \n]")).all(whole-word) { return words }
  if words.contains("\n") {
    return words.split("\n").map(line => held(line, width, size: size, look: look)).join(linebreak())
  }
  let each = words.split(" ")
  let whole = each.map(whole-word)
  each.zip(whole).map(((word, whole)) => {
    if whole { return word }
    let left = word.clusters()
    let lines = ()
    while left.len() > 0 {
      // The most letters that fit, and never none.
      let (some, most) = (1, left.len())
      while some < most {
        let half = calc.quo(some + most + 1, 2)
        if wide(look(left.slice(0, half).join())) <= width - 0.05pt { some = half } else { most = half - 1 }
      }
      lines.push(left.slice(0, some).join())
      left = left.slice(some)
    }
    lines.join(linebreak())
  }).join(" ")
}

// Labels and values, two columns: what a document says about itself.
#let labelled(lines) = {
  let gutter = 1em.to-absolute()
  let label = calc.max(..lines.map(line => wide(bold(line.label))))
  let rest = room() - gutter - label
  // Labels that leave the values no room take two fifths of the page.
  let narrow = rest < enough(text.size, split-words(lines.map(line => line.value)))
  if narrow { (label, rest) = (0.4 * room(), 0.6 * room() - gutter) }
  grid(
    columns: (if narrow { label } else { auto }, 1fr),
    column-gutter: 1em,
    row-gutter: 0.45em,
    ..lines.map(line => (
      bold(if narrow { held(line.label, label, look: bold) } else { line.label }),
      held(line.value, rest),
    )).flatten(),
  )
}

// What it comes to: a label and a figure to a line, at the right.
#let tallied(lines) = {
  let gutter = 1.5em.to-absolute()
  let label = calc.max(..lines.map(line => wide(bold(line.label))))
  let value = calc.max(..lines.map(line => wide(line.value)))
  let rest = room() - gutter - value
  let least = calc.min(label, 8 * text.size)
  if rest >= least {
    grid(
      columns: if label <= rest { (auto, auto) } else { (1fr, value + 0.1pt) },
      column-gutter: 1.5em,
      row-gutter: 0.45em,
      align: (left, right),
      ..lines.map(line => (bold(held(line.label, rest - 0.1pt, look: bold)), line.value)).flatten(),
    )
  } else {
    // A figure that leaves its label no room stands under it.
    grid(
      columns: 1fr,
      row-gutter: 0.45em,
      align: right,
      ..lines.map(line => (bold(held(line.label, room(), look: bold)), held(line.value, room()))).flatten(),
    )
  }
}

// Several lines as typed: a string's own line breaks are kept.
#let as-typed(words) = words.split("\n").map(line => held(line, room())).join(linebreak())

#let columns = inputs.columns
#let figures = range(columns.len()).filter(i => columns.at(i).numeric)
#let wordy = range(columns.len()).filter(i => not columns.at(i).numeric)
// The smallest letters a person reads on paper without looking for them.
#let smallest = 6pt

// How the lines stand under their columns.
//
// A figure is never cut and never lies over another. Where every column holds
// what is in it, that is the table as it is: figures as wide as they are, and
// words in what is left. Where one does not, in this order: the figures'
// labels go on two lines, the letters get smaller, the figures go on a line of
// their own under the words, and each figure goes on its own line beside its
// label.
#let plan() = {
  let full = text.size
  let pad = 2 * cell-inset.x
  let values = figures.map(i => calc.max(0pt, ..inputs.rows.map(row => wide(row.at(i)))))
  let labels = figures.map(i => wide(bold(columns.at(i).label)))
  let natural = values.zip(labels).map(((value, label)) => calc.max(value, label) + pad)
  let shown(kind, size, widths, words) = (kind: kind, size: size, widths: widths, words: words, values: values)
  let share(taken) = if wordy.len() == 0 { 0pt } else { (room() - taken) / wordy.len() - pad }
  let as-it-is = shown("line", full, columns.map(c => if c.numeric { auto } else { 1fr }), share(natural.sum(default: 0pt)))
  if figures.len() == 0 { return as-it-is }

  // The least a figure's column holds: its figures, and its label word by
  // word. A label's word is broken only where nothing else makes room.
  let words-of(i) = columns.at(i).label.split(" ").map(bold)
  let least = figures.zip(values).map(((i, value)) => calc.max(value, ..words-of(i).map(wide)))
  let broken = figures.zip(values).map(((i, value)) => calc.max(value, enough(full, words-of(i))))
  if wordy.len() == 0 {
    // Columns too wide together are narrowed to one width, the widest first.
    let (left, over, last) = (room(), natural.len(), -1pt)
    while over > 0 {
      let fair = left / over
      let under = natural.filter(width => width <= fair and width > last)
      if under.len() == 0 { break }
      left -= under.sum()
      over -= under.len()
      last = fair
    }
    let fair = if over > 0 { left / over } else { room() }
    if natural.zip(least).all(((width, least)) => calc.min(width, fair) >= least + pad or width <= fair) { return as-it-is }
  }
  let word = if wordy.len() == 0 or as-it-is.words >= 5 * full { 0pt } else {
    enough(full, split-words(wordy.map(i => inputs.rows.map(row => row.at(i))).flatten()))
  }
  if wordy.len() > 0 and as-it-is.words >= word { return as-it-is }

  let sizes = range(calc.floor((full - smallest) / 0.5pt) + 1).map(step => full - step * 0.5pt)
  for least in (least, broken) {
    for size in sizes {
      let k = size / full
      let left = room() - wordy.len() * (k * word + pad)
      let loose = natural.map(width => k * (width - pad) + pad)
      if loose.sum() <= left { return shown("line", size, as-it-is.widths, share(loose.sum())) }
      let tight = least.map(width => k * width + pad + 0.1pt)
      if tight.sum() <= left {
        if wordy.len() == 0 {
          let more = (left - tight.sum()) / tight.len()
          tight = tight.map(width => width + more)
        }
        let widths = columns.map(_ => 1fr)
        for (i, width) in figures.zip(tight) { widths.at(i) = width }
        return shown("line", size, widths, share(tight.sum()))
      }
    }
  }
  for least in (least, broken) {
    for size in sizes {
      let tight = least.map(width => size / full * width + 0.1pt)
      if tight.sum() + (figures.len() + 1) * pad <= room() { return shown("two", size, tight, none) }
    }
  }
  shown("each", full, none, none)
}

#let footed(words, number) = context [
  #set text(size: if roll { 6pt } else { 8pt }, fill: luma(40%))
  #context held(words, room() - 4em.to-absolute())
  #h(1fr)
  #number
]
// How tall this is at the page's width. Asked inside a `context`.
#let tall(it) = measure(it, width: room()).height
#let foot-lift = 0.3 * margin
// How tall these words are as the foot of the last page, whose number is the
// widest.
#let foot-height(words) = {
  let last = counter(page).final().first()
  tall(footed(words, numbering("1 / 1", last, last)))
}
// What an A4 foot may take: half the page is the document's, and the last 4 mm
// are what a printer cannot print on.
#let foot-room() = page.height / 2 - foot-lift - 4mm
// A foot taller than that is no foot. Every page has its first lines and the
// number, and all of it is printed once, after the document.
#let overlong() = not roll and foot-height(inputs.footer) > foot-room()
#let foot-words() = {
  if not overlong() { return inputs.footer }
  let letters = inputs.footer.clusters()
  let begun(count) = letters.slice(0, count).join() + " …"
  // The most letters that fit, and then no part of a word.
  let (some, most) = (1, letters.len())
  while some < most {
    let half = calc.quo(some + most + 1, 2)
    if foot-height(begun(half)) <= foot-room() { some = half } else { most = half - 1 }
  }
  let ends = range(1, some + 1).filter(at => at == letters.len() or letters.at(at) in (" ", "\n"))
  begun(if ends.len() > 0 { ends.last() } else { some })
}
#let foot = context footed(foot-words(), counter(page).display("1 / 1", both: true))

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

// What the foot needs at the bottom beyond the margin every page has. An
// ordinary foot stands inside it, and then this is nothing. The roll's margin
// holds one line. A4's holds what leaves 4 mm of paper under it.
#let more() = if roll { foot-height(inputs.footer) - foot-height("") } else {
  calc.max(0pt, foot-lift + calc.min(foot-height(inputs.footer), foot-room()) + 4mm - margin)
}
// How much of the page is the document's.
#let body-height() = page.height - 2 * margin - more()
// Whether something this tall stands on one page. The roll has no end.
#let fits(height) = roll or height <= body-height()
// Kept in one piece where a page can hold it. What may not break and is taller
// than its page runs off the paper, and nothing printed may be lost.
#let whole(it) = context block(breakable: not fits(tall(it)), it)

// The caption and the code. The last visible part owns them.
#let payment = whole[
  #v(0.8em)
  #if inputs.at("qr_label", default: none) != none [
    #context bold(held(inputs.qr_label, room(), look: bold))
    #v(0.3em)
  ]
  #if pay != none [#image(bytes(pay), format: "svg", width: 3.2cm)]
]

#let parts = inputs.parts.filter(part => {
  // A payment slip can consist of just the title and the code.
  if part.kind == "table" { columns.len() > 0 }
  else if part.kind == "text" { part.text.trim() != "" }
  else { part.lines.len() > 0 }
})

// These rows, ruled, under the columns, as the plan has them. `end` is what a
// table's end takes when its last row and the code are one. `titled` is whether
// the columns' titles stand over the rows, and `again` whether they do so on
// every page the table goes on over.
#let ruled(plan, rows, end: none, titled: true, again: false) = {
  let pad = 2 * cell-inset.x
  let sized(it) = if plan.size == text.size { it } else { text(size: plan.size, it) }
  let strong(it) = sized(bold(it))
  let fit(words, width, look: sized) = if type(words) == str { held(words, width, size: plan.size, look: look) } else { words }
  let one = plan.kind == "line"
  // A row's cells: its own, or one that holds the row on its lines.
  let row-of(row, look: it => it, measured: sized, head: false) = {
    if one {
      return row.enumerate().map(((i, cell)) => {
        let width = if not columns.at(i).numeric { plan.words } else if type(plan.widths.at(i)) == length { plan.widths.at(i) - pad }
        look(if width == none { cell } else { fit(cell, width, look: measured) })
      })
    }
    let inner = room() - pad
    let lines = ()
    if wordy.len() > 0 {
      let width = (inner - (wordy.len() - 1) * pad) / wordy.len()
      lines.push(grid(
        columns: (1fr,) * wordy.len(),
        column-gutter: pad,
        ..wordy.map(i => look(fit(row.at(i), width, look: measured))),
      ))
    }
    if plan.kind == "two" {
      lines.push(grid(
        columns: (1fr, ..plan.widths),
        column-gutter: pad,
        align: right,
        [],
        ..figures.zip(plan.widths).map(((i, width)) => look(fit(row.at(i), width, look: measured))),
      ))
    } else if not head {
      let value = calc.max(..plan.values)
      let label = inner - pad - value
      let beside = label >= 5 * text.size
      lines.push(grid(
        columns: if beside { (1fr, value + 0.1pt) } else { 1fr },
        column-gutter: pad,
        row-gutter: 0.45em,
        align: (x, y) => if beside and x == 0 or not beside and calc.even(y) { left } else { right },
        ..figures.map(i => (
          bold(held(columns.at(i).label, if beside { label - 0.1pt } else { inner }, look: bold)),
          fit(row.at(i), if beside { value + 0.1pt } else { inner }),
        )).flatten(),
      ))
    }
    (grid(columns: 1fr, row-gutter: 0.45em, ..lines),)
  }
  // Each figure beside its label, and no words: there is nothing to head.
  let headed = titled and (plan.kind != "each" or wordy.len() > 0)
  let titles = if headed { row-of(columns.map(c => c.label), look: bold, measured: strong, head: true) } else { () }
  let last = if end == none { () } else {
    // A non-repeating footer keeps the final row and the code in one table,
    // with the same column widths as the preceding pages.
    (table.footer(
      repeat: false,
      ..row-of(rows.last()),
      table.cell(colspan: if one { columns.len() } else { 1 }, stroke: none, inset: 0pt, align: left, end),
    ),)
  }
  sized(table(
    columns: if one { plan.widths } else { (1fr,) },
    stroke: (x, y) => if y == 0 and headed { (bottom: 0.6pt + black) } else { (bottom: 0.2pt + luma(80%)) },
    inset: cell-inset,
    align: (x, y) => if one and columns.at(x).numeric { right } else { left },
    ..if again and headed { (table.header(..titles),) } else { titles },
    ..(if end == none { rows } else { rows.slice(0, -1) }).map(row => row-of(row)).flatten(),
    ..last,
  ))
}
// How tall the last line is among the others: what it adds to them. A numeric
// column is as wide as its widest value, so those values stay; the others take
// what is left, and their words say nothing about the width.
#let last-line-height(plan) = {
  let bare = if plan.widths == none or auto not in plan.widths { () } else {
    inputs.rows.map(row => row.zip(columns).map(((cell, c)) => if c.numeric { cell } else { [] }))
  }
  tall(ruled(plan, bare + (inputs.rows.last(),))) - tall(ruled(plan, bare))
}

// How tall the columns' titles are over these rows. One row stands for them
// all: each figure's column is as wide as its widest value.
#let titles-height(plan) = {
  let widest = columns.map(_ => [])
  for (i, value) in figures.zip(plan.values) { widest.at(i) = box(width: value) }
  tall(ruled(plan, (widest,))) - tall(ruled(plan, (widest,), titled: false))
}

#let document = context [
  // The workspace's own paper. A page prints without one rather than refusing
  // to print, so this asks whether there is a logo rather than assuming.
  #if inputs.logo != none [
    #align(right)[#image(bytes(inputs.logo), height: logo-height)]
    #v(0.2em)
  ]

  = #held(inputs.title, room(), size: 1.4 * text.size, look: it => text(size: 1.4em, bold(it)))

  // What other modules put in the screen's slots — a mark, a statement — a
  // line each, under the title. None, and nothing is printed here.
  #for mark in inputs.marks [
    #text(size: 8pt, held(mark, room(), size: 8pt, look: it => text(size: 8pt, it)))
    #linebreak()
  ]

  #let lines = plan()
  // The titles stand on every page of a long table. Titles that would take
  // more than a third of each page stand once, as a row that may break.
  #let titles = if roll or columns.len() == 0 { 0pt } else { titles-height(lines) }
  #let again = not roll and titles <= body-height() / 3
  #for (i, part) in parts.enumerate() {
    // `paid`: the last line and the code are one, at the table's end.
    let body(paid: false) = if part.kind == "lines" [
      #v(0.2em)
      #labelled(part.lines)
      #v(0.4em)
    ] else if part.kind == "table" [
      #v(0.4em)
      #ruled(lines, inputs.rows, end: if paid { text(size: text.size, payment) }, again: again)
      #if inputs.rows.len() == 0 [
        #v(1em)
        #align(center)[#text(fill: luma(50%))[—]]
      ]
    ] else if part.kind == "totals" [
      // What it comes to, under its lines: before tax, the tax, the total.
      #v(0.8em)
      #align(right)[
        #tallied(part.lines)
      ]
    ] else if part.kind == "text" [
      #v(0.6em)
      #if part.label != none [
        #bold(held(part.label, room(), look: bold))
        #linebreak()
      ]
      #as-typed(part.text)
    ] else if part.kind == "signatures" [
      // Room to sign over each name.
      #v(1.6em)
      #let each = (room() - (part.lines.len() - 1) * 2em.to-absolute()) / part.lines.len()
      #grid(
        columns: (1fr,) * part.lines.len(),
        column-gutter: 2em,
        // `who`, not `line`: the name would hide the function that draws one.
        ..part.lines.map(who => stack(
          spacing: 0.5em,
          text(size: 8pt, fill: luma(40%), held(who.label, each, size: 8pt, look: it => text(size: 8pt, it))),
          v(2.4em),
          line(length: 100%, stroke: 0.4pt),
          bold(held(who.value, each, look: bold)),
        )),
      )
    ]
    // The code stays with what stands before it where a page holds both.
    // Where none does, that part breaks over pages and the code follows it.
    if pay == none or i < parts.len() - 1 {
      body()
    } else if part.kind == "table" and inputs.rows.len() > 0 {
      context {
        let paid = fits(last-line-height(lines) + tall(payment) + if again { titles } else { 0pt })
        body(paid: paid)
        if not paid { payment }
      }
    } else {
      whole[#body() #payment]
    }
  }

  #if parts.len() == 0 and pay != none [#payment]

  #if overlong() {
    whole[
      #v(1.2em)
      #set text(size: 8pt, fill: luma(40%))
      #context as-typed(inputs.footer)
    ]
  }

  // Uploaded PDF pages, after the document, each of their pages in order.
  // An empty list adds no page.
  #if type(extras) == array [
    #for extra in extras [
      #for n in range(1, extra.pages + 1) [
        #pagebreak()
        // Not into a foot that took more than its margin.
        #context image(
          extra.bytes, format: "pdf", page: n, width: 100%, fit: "contain",
          height: if not roll and more() > 0pt { 100% } else { auto },
        )
      ]
    ]
  ]
]

// A foot that needs more than the margin is given the height it adds, or its
// last lines would be off the paper.
#let printed = context {
  let more = more()
  set page(margin: (rest: margin, bottom: margin + more), footer-descent: foot-lift) if more > 0pt
  document
}

#if roll [
  #set page(width: 80mm, height: auto, margin: margin, footer: foot, background: across)
  #set text(size: 7pt)
  #printed
] else [
  #set page(paper: "a4", margin: margin, footer: foot, background: across)
  #set text(size: 9pt)
  #printed
]
