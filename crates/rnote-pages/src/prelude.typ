#let ink = rgb("#222222")
#let muted = rgb("#6f6f72")
#let rule = rgb("#dcdcde")
// `mono` is a function of math.
#let mono-font = "DejaVu Sans Mono"
#set text(size: look.size, fill: ink, lang: "en", hyphenate: look.columns > 1)
#set text(font: look.font) if look.font != none
#set page(
  paper: look.paper,
  columns: look.columns,
  margin: (x: look.side, top: look.top, bottom: look.top + 2mm),
  footer: if look.numbers { context align(center, text(0.82em, fill: muted, counter(page).display())) },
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
#let fit(name, dot, width, alt, room) = {
  let size = measure(image(name))
  if size.width <= 0pt or size.height <= 0pt or room <= 0pt { return }
  let wide = calc.min(room, if width == none { size.width * dot } else { width * 0.75pt })
  let high = size.height * (wide / size.width)
  image(name, alt: alt, width: wide * calc.min(1, look.tall / high))
}
#let picture(name, dot, width, alt) = block(width: 100%, breakable: false, align(center, layout(
  size => fit(name, dot, width, alt, size.width),
)))
#let inline-picture(name, dot, width, alt) = context box(fit(name, dot, width, alt, look.wide))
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
