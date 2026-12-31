import { box, col, image, label, row, skin } from "rnote/skin";

const paper = image("paper.jpg");
const hills = image("hills.png", { fit: "contain" });
const boat = image("boat.png", { fit: "contain" });

const two = (n: number) => String(n).padStart(2, "0");

/** A sheet of mulberry paper with a coast in ink. */
export const scroll = skin("Scroll", {
  options: { coast: true },

  *setup(ui, options) {
    yield* ui.theme({
      base: "Paper",
      mode: "light",
      light: { text: "#292820", muted: "#655e52", accent: "#a03f2b", page: "#f7f4ea", line: "#cfc9ba" },
      textFont: "Baskerville",
      windowFont: "Baskerville",
      headingFont: "Baskerville",
      textSize: 21,
      lineHeight: 1.667,
      lineWidth: 534,
      radius: 1,
    });
    yield* ui.noteText({
      gap: 30,
      folds: "hover",
      title: { size: 76 },
      heading: { bold: false },
      heading2: { size: 35, space: 26 },
      quote: { italic: true, color: "#5f5547", border: "#accent", indent: 28 },
      done: { color: "#muted" },
      task: { color: "#accent", mark: "brush", round: 0, size: 18, indent: 39, space: 13 },
      code: { fill: "#e8e2d3", border: "#c9bda3", size: 15 },
    });

    yield* ui.plot({
      colors: ["#26404a", "#a03f2b", "#8a6a2f", "#5b7a6d", "#7d5a6b", "#4a6b8a", "#b57a4a", "#6b6041"],
      ramp: ["#d9d2bd", "#7d9a96", "#26404a"],
      flames: ["#c0cfc8", "#e6c8ae", "#dfac9a", "#cdbfcb", "#d8d0a8", "#b9c7d3", "#e0ddcc", "#c9d3b0"],
    });

    yield* ui.window((w) =>
      box(
        { fill: paper },
        options.coast && w.hasSidebar && box({ fill: hills, at: { left: 0, bottom: 0 }, width: 323, height: 285 }),
        row(
          { align: "stretch" },
          w.hasSidebar &&
            col(
              { width: 323, pad: [53, 50, 0, 49] },
              box({ at: { top: 0, right: 0, bottom: 0 }, width: 1, fill: "#6b6041", opacity: 0.2 }),
              row(
                { spread: "between" },
                label(w.vault.toUpperCase(), { font: "System", size: 12, spacing: 1.2 }),
                w.newNote({ size: 20 }),
              ),
              w.search({
                size: 21,
                gap: 14,
                height: 76,
                pad: [18, 0, 0, 0],
                color: "#muted",
                border: "#line",
                sides: [0, 0, 1, 0],
              }),
              w.files({ grow: true, pad: [21, 0, 0, 0] }),
              w.openSettings({ italic: true, size: 19, color: "#muted", pad: [16, 0, options.coast ? 330 : 40, 0] }),
            ),
          col(
            { grow: true, align: "stretch" },
            w.tabs({ height: 85, gap: 40, pad: [44, w.hasSidebar ? 260 : 160, 0, w.hasSidebar ? 163 : 52] }),
            w.note({ grow: true }),
          ),
        ),
        row(
          { at: { left: 104, top: 7 }, width: 30, height: 26, spread: "center", press: "toggle-sidebar", hover: { fill: "#e8e2d3" }, pressed: { opacity: 0.6 } },
          box({ width: 18, height: 14, round: 2, border: "#muted" }, box({ at: { left: 5, top: 0, bottom: 0 }, width: 1, fill: "#muted" })),
        ),
      ),
    );

    yield* ui.settings((s) =>
      box(
        { fill: paper, border: s.isPanel ? "#9d8f73" : undefined },
        options.coast && box({ fill: hills, at: { left: 0, bottom: 0 }, width: 172, height: 152 }),
        row(
          { align: "stretch" },
          col(
            { width: s.isNarrow ? 200 : 323, pad: [58, s.isNarrow ? 16 : 50, 0, s.isNarrow ? 20 : 55] },
            box({ at: { top: 0, right: 0, bottom: 0 }, width: 1, fill: "#6b6041", opacity: 0.2 }),
            label("Settings", { size: 33 }),
            s.search({ size: 19, height: 58, pad: [18, 0, 0, 0] }),
            s.pages({ pad: [12, 0, 0, 0] }),
            s.back({ italic: true, size: 19, color: "#muted", pad: [20, 0, 0, 0] }, "\u2039  Back to notes"),
          ),
          col(
            { grow: true, pad: [84, s.isNarrow ? 24 : 160, 0, s.isNarrow ? 24 : 114] },
            row({ spread: "between" }, label(s.title, { size: 48 }), s.scopes),
            s.page({ grow: true, pad: [26, 0, 0, 0] }),
          ),
        ),
      ),
    );
    yield* ui.settingsPage(
      { height: 45, size: 23, selected: { color: "#accent" }, hover: { color: "#accent" } },
      (page) => row(label(page.title, { grow: true }), page.isOpen && box({ width: 6, height: 6, round: 3, fill: "#accent" })),
    );
    yield* ui.setting({ height: 56, size: 19, bold: false, border: "#line", sides: [0, 0, 1, 0] });

    yield* ui.settingTitle({ size: 21, bold: false, color: "#accent" });

    yield* ui.popup((popup) => box({ fill: paper, border: "#9d8f73", round: 1 }, popup.body));
    yield* ui.result({
      size: 20,
      round: 0,
      selected: { fill: "#e8dcc8", color: "#accent" },
      hover: { color: "#accent" },
    });

    yield* ui.menu({ fill: "#f6f2e6", border: "#9d8f73", round: 1, size: 15, selected: { fill: "#e8dcc8", color: "#accent", round: 0 } });
    yield* ui.tip({ fill: "#292820", color: "#f6f2e6", border: "#292820", round: 1 });

    yield* ui.note((note) =>
      box(
        note.body(),
        note.count > 0 &&
          label(`${two(note.index + 1)}   /   ${two(note.count)}`, {
            at: { top: -31, right: 112 },
            font: "System",
            size: 12,
            spacing: 1.2,
            color: "#muted",
          }),
        box(
          { at: { top: 63, right: 14, bottom: 63 }, width: 3 },
          box({ at: { top: 0, bottom: 0, left: 1 }, width: 1, fill: "#c6bdab" }),
          note.scroll({ at: { top: 0, bottom: 0, left: 0 }, width: 3, round: 1, color: "#8d8574" }),
        ),
      ),
    );

    if (options.coast) yield* ui.margin("right", { width: 180 }, () => box(box({ fill: boat, at: { right: 0, bottom: 0 }, width: 180, height: 214 })));

    yield* ui.file({ height: 52, size: 22, selected: { color: "#accent" }, hover: { color: "#accent" } }, (file) =>
      row(
        label(two(file.index + 1), { width: 41, size: 15, color: file.isOpen ? "#accent" : "#muted" }),
        label(file.count > 0 ? `${file.title} \u2026` : file.title, { grow: true, pad: [0, 0, 0, file.depth * 16] }),
        file.isOpen && box({ width: 6, height: 6, round: 3, fill: "#accent" }),
      ),
    );

    yield* ui.tab((tab) =>
      row(
        {
          size: 19,
          gap: 16,
          height: 40,
          pad: [0, 0, 5, 0],
          color: tab.isOpen ? "#text" : "#muted",
          border: tab.isOpen ? "#accent" : undefined,
          sides: [0, 0, 1, 0],
        },
        label(tab.title),
        tab.close(),
      ),
    );
  },
});
