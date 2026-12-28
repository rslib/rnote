import { box, col, image, label, row, skin } from "rnote/skin";

const paper = image("paper.jpg");
const coast = image("coast.png");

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
    });
    yield* ui.noteText({
      align: "left",
      gap: 30,
      folds: "hover",
      title: { size: 76 },
      heading: { bold: false },
      heading2: { size: 35, space: 26 },
      quote: { italic: true, color: "#5f5547", border: "#accent", indent: 28 },
      done: { color: "#muted" },
      task: { color: "#accent", mark: "brush", round: 0, size: 18, indent: 39, space: 13 },
    });

    yield* ui.window((w) =>
      box(
        { fill: paper },
        options.coast && box({ fill: coast, at: { left: 0, bottom: 0 }, width: 860, height: 285 }),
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
            w.note({ grow: true, pad: [0, 0, 0, w.hasSidebar ? 133 : 22] }),
          ),
        ),
      ),
    );

    yield* ui.note((note) =>
      box(
        note.body({ pad: [0, 96, 0, 0] }),
        note.count > 0 &&
          label(`${two(note.index + 1)}   /   ${two(note.count)}`, {
            at: { top: -31, right: 112 },
            font: "System",
            size: 12,
            spacing: 1.2,
            color: "#muted",
          }),
        box(
          { at: { top: 63, right: 62, bottom: 149 }, width: 3 },
          box({ at: { top: 0, bottom: 0, left: 1 }, width: 1, fill: "#c6bdab" }),
          note.scroll({ at: { top: 0, bottom: 0, left: 0 }, width: 3, round: 1, color: "#8d8574" }),
        ),
      ),
    );

    yield* ui.file({ height: 52, size: 22, selected: { color: "#accent" }, hover: { color: "#accent" } }, (file) =>
      row(
        label(two(file.index + 1), { width: 41, size: 15, color: file.isOpen ? "#accent" : "#muted" }),
        label(file.isFolder ? `${file.title} \u2026` : file.title, { grow: true, pad: [0, 0, 0, file.depth * 16] }),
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
