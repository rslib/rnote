#let ink = rgb("#222222")
#let muted = rgb("#6f6f72")
#let rule = rgb("#dcdcde")
// `mono` is a function of math.
#let mono-font = "DejaVu Sans Mono"
#let page-number() = align(center, text(0.82em, fill: muted, context counter(page).display()))
#let is-turned() = query(label("rnote,sheet")).any(it => it.value.last() and it.location().page() == here().page())
#set text(size: look.size, fill: ink, lang: "en", hyphenate: look.columns > 1)
#set text(font: look.font) if look.font != none
#set page(
  paper: look.paper,
  columns: look.columns,
  margin: (x: look.side, top: look.top, bottom: look.top + 2mm),
  footer: if look.numbers { context if not is-turned() { page-number() } },
)
#set columns(gutter: 7mm)
#set par(leading: 0.68em, spacing: 1.05em, justify: look.columns > 1)
#show heading: set text(weight: 650)
#show heading: set block(sticky: true, above: if look.columns > 1 { 1.4em } else { 1.7em }, below: 0.75em)
#show heading: it => {
  let sizes = if look.columns > 1 { (1.25em, 1.1em) } else { (1.45em, 1.2em) }
  set text(sizes.at(it.level - 1, default: 1em) / if it.level == 1 { 1.4 } else if it.level == 2 { 1.2 } else { 1 })
  it
}
#show link: it => underline(stroke: 0.5pt + muted, offset: 2.2pt, it)
#show raw: set text(font: mono-font, size: 0.86em)
#show raw.where(block: true): it => block(
  width: 100%,
  inset: (x: 10pt, y: 8pt),
  radius: 3pt,
  fill: rgb("#f6f6f7"),
  stroke: 0.5pt + rule,
  align(left, it),
)
#show math.equation: set text(font: "New Computer Modern Math")
// A formula that is wider than the text gets smaller.
#show math.equation.where(block: true): it => layout(room => {
  let wide = measure(it).width
  if wide > room.width and room.width > 0pt { align(center, scale(room.width / wide * 100%, reflow: true, box(width: wide, it))) } else { it }
})
#show table: set par(leading: 0.5em, justify: false)
#set list(marker: text(fill: muted)[•], indent: 0.2em, body-indent: 0.7em)
// Many fonts have few small letters of their own, or say a wrong size for them.
#set super(typographic: false, size: 0.65em, baseline: -0.42em)
#set sub(typographic: false, size: 0.65em, baseline: 0.18em)
#set enum(indent: 0.2em, body-indent: 0.6em)
#show bibliography: set text(size: 0.9em)
#show bibliography: set par(leading: 0.55em, justify: false)
#set footnote.entry(separator: line(length: 25%, stroke: 0.5pt + rule))

// The key of a paper is a label too. It never has a comma.
#let mark(line) = [#metadata(line)#label("rnote,line")]
// The heading can be in a part that is not on the pages.
#let go-to(name, body) = context {
  let found = query(label(name))
  if found.len() > 0 { link(found.first().location(), body) } else { body }
}
#let title(body) = {
  let it = text(size: 2em, weight: 700, hyphenate: false, body)
  if look.columns > 1 {
    place(top + center, scope: "parent", float: true, clearance: 7mm, align(center, par(justify: false, it)))
  } else {
    block(below: 1.6em, it)
  }
}
#let lost(key, place) = text(fill: rgb("#a8502a"), "[" + key + "?" + place + "]")
// Each paper has the number of its part and the number of its file.
#let references(papers, head, style) = {
  let papers = papers.filter(it => it.first() not in bad)
  if papers.len() > 0 {
    head
    bibliography(papers.map(it => read("/" + str(it.last()), encoding: none)), title: none, style: style)
  }
}
#let quiet(body) = block(text(fill: muted, style: "italic", body))
#let source(text) = raw(block: true, text)
#let bar(color, body) = block(width: 100%, inset: (left: 11pt, y: 2pt), stroke: (left: 2pt + color), body)
#let quoted(body) = bar(rule, text(fill: ink.lighten(25%), body))
#let callout(color, head, whole, body) = block(
  width: 100%,
  breakable: not whole,
  inset: (left: 11pt, y: 2pt),
  stroke: (left: 2pt + color),
  { block(sticky: true, below: 0.7em, text(weight: 650, fill: color, head)); body },
)
#let embedded(head, body) = bar(rule, { block(sticky: true, below: 0.7em, text(0.86em, fill: muted, head)); body })
#let tasks(body) = block(above: 1.05em, below: 1.05em, body)
#let task(done, body) = block(above: 0.68em, below: 0.68em, grid(
  columns: (0.95em, 1fr),
  column-gutter: 0.55em,
  // The first line is as tall as its large letters.
  box(height: 0.68em, align(horizon, move(dy: -0.08em, box(
    width: 0.82em,
    height: 0.82em,
    radius: 1.5pt,
    stroke: 0.7pt + muted,
    fill: if done { ink },
    if done { align(center + horizon, text(0.6em, fill: white, font: mono-font)[✓]) },
  )))),
  body,
))
// `dot` is what a point of its own width is on paper.
#let fit(name, dot, width, alt, room, tall) = {
  let size = measure(image(name))
  if size.width <= 0pt or size.height <= 0pt or room <= 0pt { return }
  let wide = calc.min(room, if width == none { size.width * dot } else { width * 0.75pt })
  let high = size.height * (wide / size.width)
  image(name, alt: alt, width: wide * calc.min(1, tall / high))
}
#let picture(name, dot, width, alt, tall: look.tall) = block(width: 100%, breakable: false, align(center, layout(
  size => fit(name, dot, width, alt, size.width, tall),
)))
#let inline-picture(name, dot, width, alt, tall: look.tall) = context box(fit(name, dot, width, alt, look.wide, tall))
#let grid-table(columns, align, whole, small, head, ..cells) = {
  set text(0.86em) if small
  show table: set block(breakable: not whole)
  let count = columns.len()
  table(
    columns: columns,
    align: align,
    stroke: none,
    inset: (x: if look.columns > 1 or small { 3pt } else { 6pt }, y: if look.columns > 1 { 4pt } else { 5pt }),
    table.header(
      table.hline(stroke: 0.8pt + ink),
      ..head.map(it => strong(it)),
      table.hline(stroke: 0.5pt + ink),
    ),
    ..cells.pos().chunks(count).intersperse((table.hline(stroke: 0.4pt + rule),)).flatten(),
    table.hline(stroke: 0.8pt + ink),
  )
}

// A px of a board is a pt here, until all of the board gets its scale.
#let lines(file, w, h) = place(image("/" + str(file), width: w * 1pt, height: h * 1pt))
#let card-text(size, body) = block(above: 7pt, text(size: size * 1pt, body))
#let card-title(body) = block(below: 4pt, text(size: 14pt, weight: 600, body))
#let card-small(body) = block(above: 4pt, below: 4pt, text(size: 11pt, fill: muted, body))
#let card-label(body) = box(fill: white.transparentize(12%), inset: (x: 6pt, y: 2pt), radius: 3pt, body)
#let card-picture(file) = block(height: 1fr, width: 100%, image("/" + str(file), width: 100%, height: 100%, fit: "contain"))
#let card(x, y, w, h, fill: none, border: none, round: 0, back: none, pad: 0, centered: false, fits: false, body) = place(
  dx: x * 1pt,
  dy: y * 1pt,
  box(width: w * 1pt, height: h * 1pt, fill: fill, stroke: border, radius: round * 1pt, clip: true, {
    if back != none { lines(back, w, h) }
    set text(size: 14pt, hyphenate: false)
    set text(font: look.board-font) if look.board-font != none
    set par(leading: 0.55em, spacing: 0.85em, justify: false)
    show heading: set block(above: 1em, below: 0.6em)
    set heading(outlined: false, bookmarked: false)
    let it = if centered { align(center + horizon, body) } else { body }
    // Text that is too long runs out of the card. In a low block its rows would lie on each other.
    let high = if fits { calc.max(0, h - 2 * pad) * 1pt } else { 20000pt }
    let wide = calc.max(0, w - 2 * pad) * 1pt
    place(top + left, dx: pad * 1pt, dy: pad * 1pt, block(width: wide, height: high, breakable: false, it))
  }),
)
#let crop(x, y, w, h, size, body) = scale(size * 100%, reflow: true, box(
  width: w * 1pt,
  height: h * 1pt,
  clip: true,
  place(dx: -x * 1pt, dy: -y * 1pt, body),
))
#let sheet-name(name) = text(0.86em, fill: muted, name)
#let sheet-label(number, value) = [#metadata(value)#label("sheet," + str(number))]
#let sheet-page(flipped, side, name, body) = page(columns: 1, flipped: flipped, margin: side, {
  set align(center + horizon)
  set text(font: look.board-font) if look.board-font != none
  body
  if name != "" { v(8pt, weak: true); sheet-name(name) }
})
// The largest scale of a board, where a px is as large as on a screen.
#let sheet-in-text(name, w, h, body) = block(width: 100%, breakable: false, align(center, {
  layout(room => if room.width > 0pt {
    crop(0, 0, w, h, calc.min(0.75, room.width / w / 1pt, look.tall / h / 1pt), body)
  })
  v(0.7em, weak: true)
  sheet-name(name)
}))
#let sheet-at(name, number) = context {
  let at = query(label("sheet," + str(number))).first().location()
  block(text(fill: muted)[The board #link(at, name) is on page #counter(page).at(at).first().])
}
#let sheet-wide(name, number, line, w, h, body) = place(auto, scope: "parent", float: true, clearance: 7mm, {
  let edge = [#metadata(line)#label("rnote,wide")]
  sheet-label(number, none)
  edge
  sheet-in-text(name, w, h, body)
  edge
})
// It is as large as the text of a page, so nothing goes beside it.
#let sheet-alone(name, number, line, turned, wide, high, w, h, body) = {
  let (wide, high) = if turned { (high, wide) } else { (wide, high) }
  let it = box(width: wide, height: high, align(center + horizon, {
    crop(0, 0, w, h, calc.min(1, wide / w / 1pt, (high - 24pt) / h / 1pt), body)
    v(8pt, weak: true)
    sheet-name(name)
    if turned and look.numbers { place(bottom + center, dy: 8mm, page-number()) }
  }))
  place(auto, scope: "parent", float: true, clearance: 0pt, {
    sheet-label(number, none)
    [#metadata((line, turned))#label("rnote,sheet")]
    if turned { rotate(-90deg, reflow: true, it) } else { it }
  })
}
