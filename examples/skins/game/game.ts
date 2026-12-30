import { type Agent, box, type BoxStyle, type ButtonStyle, type Child, col, type Color, type Command, type Drawing, fade, image, label, type LabelStyle, type Picture, row, skin } from "rnote/skin";

const hide = image("hide.jpg");
const vellum = image("vellum.jpg", { fit: "stretch" });
const picture = (name: string) => image(`${name}.png`, { fit: "contain" });
const art = {
  gem: picture("gem"),
  leaf: picture("leaf"),
  chest: picture("chest"),
  lens: picture("lens"),
  finial: picture("finial"),
  stud: picture("stud"),
  ship: picture("ship"),
  compass: picture("compass"),
};
const corners = {
  topLeft: picture("corner-tl"),
  topRight: picture("corner-tr"),
  bottomLeft: picture("corner-bl"),
  bottomRight: picture("corner-br"),
};
const faces = [picture("owl"), picture("fox"), picture("raven"), picture("badger")];

const TITLES = "Copperplate";
const GOLD = "#e6bb72";
const LIT = "#ffe5a1";
const PALE = "#e0cfac";
const BRASS = "#97713f";
const INK = "#3e2617";
const RUBY = "#852f23";
const crimson = fade(["#67241e", "#9d3623", "#63201c"]);
const button: ButtonStyle = {
  fill: fade(["#7d2a20", "#4f1512"]),
  color: LIT,
  border: "#b98a4a",
  round: 2,
  hover: { fill: fade(["#a53f26", "#6d2318"]) },
  pressed: { fill: fade(["#421010", "#71261d"]) },
};

const icon = (name: keyof typeof art, width: number, height = width, style: BoxStyle = {}) =>
  box({ width, height, fill: art[name], ...style });

/** Gold letters with a dark edge under them. */
const title = (text: string, size: number, style: LabelStyle = {}) => {
  const look = { font: TITLES, bold: true, size };
  return box(
    style,
    label(text, { ...look, color: "#080705", at: { left: 1, top: 2, right: 0 } }),
    label(text, { ...look, color: GOLD }),
  );
};

/** The button at the bottom of the list, and its words. */
const plate: BoxStyle = { grow: true, height: 44, border: BRASS, round: 4 };
const words = (text: string) => row({ grow: true, spread: "center" }, title(text, 16));

/** A line with a point at each end. */
const rule = (style: BoxStyle = {}) =>
  row({ height: 8, ...style }, icon("finial", 8), box({ grow: true, height: 1, fill: BRASS }), icon("finial", 8));

/** Boxes in each other, one for each color of the metal. */
const rim = (inside: Drawing, colors: readonly Color[] = ["#080905", "#9d743e", "#ebca84", "#56361d", "#191310", "#80572d"]) =>
  colors.reduceRight((held, border, i) => box({ border, round: 6 - i }, held), inside);

const ornaments = (side: number) => [
  box({ at: { left: 0, top: 0 }, width: side, height: side, fill: corners.topLeft }),
  box({ at: { right: 0, top: 0 }, width: side, height: side, fill: corners.topRight }),
  box({ at: { left: 0, bottom: 0 }, width: side, height: side, fill: corners.bottomLeft }),
  box({ at: { right: 0, bottom: 0 }, width: side, height: side, fill: corners.bottomRight }),
];

/** The dark leather with its gold edge, around the whole window. */
const board = (...inside: Child[]) =>
  box(
    { fill: hide, pad: 12, color: PALE },
    box(rim(row({ align: "stretch" }, ...inside)), ...ornaments(78)),
  );

const studs = (from: number) =>
  [{ left: from, top: from }, { right: from, top: from }, { left: from, bottom: from }, { right: from, bottom: from }].map((at) =>
    icon("stud", 10, 10, { at }),
  );

/** A sheet of vellum in a brass frame. */
const sheet = (style: BoxStyle, ...inside: Child[]) =>
  box(
    { border: "#714823", sides: 5, round: 4, shadow: true, fill: vellum, color: INK, ...style },
    box({ at: { left: 9, top: 9, right: 9, bottom: 9 }, border: "#936536" }),
    ...studs(5),
    ...inside,
  );

/** The buttons of the window, as three studs. */
const stud = (press: Command, fill: Color) =>
  box({ width: 13, height: 13, round: 7, border: "#e1ad5a", fill, press, hover: { fill: LIT }, pressed: { opacity: 0.6 } });
const studsOfWindow = () => row({ gap: 8, height: 13 }, stud("close-window", "#9d3623"), stud("minimize-window", "#a77a2e"), stud("zoom-window", "#2f8571"));

/** Hides or shows the list of notes. */
const listSwitch = () =>
  row(
    { width: 30, height: 24, spread: "center", round: 4, press: "toggle-sidebar", hover: { fill: "#0c1719" }, pressed: { opacity: 0.6 } },
    box({ width: 18, height: 14, round: 4, border: "#e1ad5a" }, box({ at: { left: 5, top: 0, bottom: 0 }, width: 1, fill: "#e1ad5a" })),
  );

const progress = (done: number, total: number, width: number) =>
  total <= 10
    ? row(
        { gap: 6, height: 9 },
        ...Array.from({ length: total }, (_, i) =>
          box({ grow: true, height: 9, round: 1, border: "#936936", fill: i < done ? fade(["#ffe698", "#ba7631"]) : "#0e1413" }),
        ),
      )
    : box(
        { height: 9, round: 1, border: "#936936", fill: "#0e1413" },
        box({ at: { left: 0, top: 0, bottom: 0 }, width: Math.round((width * done) / total), fill: fade(["#ffe698", "#ba7631"]) }),
      );

/** A face for each agent by its name. Two of them share one only when there are more than four. */
const facesOf = (agents: readonly Agent[]) => {
  const taken: number[] = [];
  for (const { name } of agents) {
    let at = [...name].reduce((sum, letter) => (sum * 31 + letter.charCodeAt(0)) % 9973, 7) % faces.length;
    while (taken.length < faces.length && taken.includes(at)) at = (at + 1) % faces.length;
    taken.push(at);
  }
  return taken.map((at) => faces[at]);
};

const member = (agent: Agent, height: number, face?: Picture) => {
  const wrote = agent.last === "edit";
  return row(
    { height, gap: 13, round: 4, press: { open: agent.path }, hover: { fill: "#0c1719" } },
    box({ width: height - 16, height: height - 16, fill: face }),
    col(
      { grow: true, gap: 5 },
      label(agent.name, { size: 21, bold: true, color: LIT }),
      row(
        { gap: 8 },
        box({ width: 9, height: 9, round: 5, border: "#926b37", fill: wrote ? "#d0603c" : "#48a582" }),
        label(`${wrote ? "Wrote in" : "Read"} ${agent.title}`, { grow: true, size: 15, italic: true, color: "#ddceac" }),
      ),
    ),
  );
};

/** A window of an old game. The agents that work in the vault are your party. */
export const game = skin("Game", {
  options: { party: true },

  *setup(ui, options) {
    yield* ui.theme({
      base: "Paper",
      mode: "light",
      light: { text: INK, muted: "#725233", accent: RUBY, page: "#eed198", sidebar: "#ecd09a", line: "#b08c52" },
      textFont: "Georgia",
      windowFont: "Georgia",
      headingFont: TITLES,
      textSize: 20,
      lineHeight: 1.65,
      lineWidth: 600,
      radius: 3,
    });
    yield* ui.noteText({
      align: "left",
      gap: 24,
      folds: "hover",
      title: { size: 52, border: "#956233" },
      heading: { bold: true },
      heading2: { size: 29, color: RUBY, space: 22 },
      quote: { italic: true, color: "#623d26", border: "#956233", indent: 20 },
      done: { color: "#725233" },
      task: { color: RUBY, border: "#69431e", fill: "#e2c284", mark: "brush", round: 2, size: 21, indent: 39, space: 12 },
      code: { fill: "#e6c88b", border: "#a87f45", size: 15 },
    });
    yield* ui.plot({
      colors: [RUBY, "#1f6f66", "#8a5a1c", "#34557d", "#6d3f63", "#5d6b2a", "#a34f24", "#4a4038"],
      ramp: ["#ecd3a0", "#b3632f", "#5e1a14"],
      flames: ["#d99a72", "#b9c39a", "#e4b968", "#9dbfb4", "#c9a0a0", "#d6c08a", "#c98a5a", "#b3b6b0"],
    });

    yield* ui.window((w) => {
      const party = facesOf(w.agents);
      const isFull = w.agents.length > 3;
      const more = w.agents.length - 5;
      const side = w.isWide ? { width: 316, left: 34 } : { width: 262, left: 22 };
      return board(
        w.hasSidebar &&
          col(
            { width: side.width, pad: [18, 24, 24, side.left] },
            row({ height: 24, spread: "between", movesWindow: true }, studsOfWindow(), listSwitch()),
            title("Quest Log", 28, { height: 44 }),
            rule({ height: 30 }),
            w.search(
              { height: 44, pad: [0, 14], gap: 14, fill: "#090f10", border: "#81613c", round: 4 },
              icon("lens", 20),
              label("Search notes", { grow: true, size: 17, italic: true, color: "#d7c7a4" }),
            ),
            w.files({ grow: true, pad: [18, 0, 0, 0] }),
            w.tasks.total > 0 &&
              col(
                { gap: 9, pad: [6, 0, 20, 0] },
                rule({ height: 26 }),
                title(w.title, 17),
                label(`${w.tasks.done} of ${w.tasks.total} tasks complete`, { size: 16, italic: true, color: "#dfcaa2" }),
                progress(w.tasks.done, w.tasks.total, side.width - side.left - 26),
              ),
            row(
              { gap: 10 },
              w.openSettings(plate, words("Settings")),
              w.newNote(plate, words("New note")),
            ),
          ),
        col(
          { grow: true, pad: [20, w.isNarrow ? 14 : 16, 18, w.hasSidebar ? 10 : 18] },
          row(
            { height: 50, align: "end", gap: 8, pad: [0, 24] },
            !w.hasSidebar && box({ pad: [0, 10, 10, 6] }, row({ height: 24, gap: 12 }, studsOfWindow(), listSwitch())),
            w.tabs({ grow: true, height: 50, gap: 6, align: "end" }),
          ),
          box(
            { grow: true, shadow: true, round: 6 },
            rim(
              col(
                { fill: vellum, color: INK },
                box({ at: { left: 16, top: 16, right: 16, bottom: 16 }, border: "#946a34", round: 2 }),
                w.note({ grow: true, pad: [20, 0, w.isNarrow ? 17 : 0, w.isWide ? 40 : 0] }),
                !w.isNarrow && row({ height: 88, spread: "center", pad: [0, 0, 20, 0] }, icon("ship", 340, 68)),
              ),
            ),
            ...ornaments(66),
          ),
        ),
        w.hasPanel
          ? col({ width: w.isWide ? 340 : 270, pad: [26, w.isWide ? 28 : 16, 22, 6] }, sheet({ grow: true, pad: 20 }, w.panel))
          : options.party &&
              w.isWide &&
              col(
                { width: 304, pad: [18, 30, 20, 12] },
                box({ height: 24, movesWindow: true }),
                title("Party", 28, { height: 44 }),
                rule({ height: 30 }),
                col(
                  { gap: isFull ? 8 : 16, pad: [6, 0, 14, 0] },
                  ...w.agents.slice(0, 5).map((agent, i) => member(agent, isFull ? 80 : 92, party[i])),
                  w.agents.length === 0 && label("No agent is here yet.", { size: 16, italic: true, color: "#ddceac", height: 40 }),
                  more > 0 && label(`and ${more} more`, { size: 15, italic: true, color: "#ddceac" }),
                ),
                !isFull && rule({ height: 30 }),
                !isFull && box({ grow: true, pad: 20 }, box({ grow: true, fill: art.compass })),
              ),
      );
    });

    yield* ui.note((note) =>
      box(
        note.body({ pad: [0, 40, 0, 36] }),
        box({ at: { top: 54, right: 22, bottom: 54 }, width: 7 }, note.scroll({ round: 3, color: "#a87f45" })),
      ),
    );

    yield* ui.file({ height: 50, size: 19, color: PALE }, (file) =>
      row(
        {
          height: 46,
          pad: [0, 10, 0, 16 + file.depth * 16],
          gap: 16,
          round: 3,
          color: file.isOpen ? LIT : PALE,
          border: file.isOpen ? "#bd8742" : undefined,
          fill: file.isOpen ? crimson : undefined,
          hover: file.isOpen ? {} : { fill: "#26363a" },
        },
        file.isOpen ? icon("gem", 20, 26) : icon(file.isFolder ? "chest" : "leaf", 20, 24),
        label(file.title, { grow: true }),
        file.isFolder && label(file.isUnfolded ? "\u2212" : "+", { color: GOLD }),
      ),
    );

    yield* ui.tab((tab) =>
      row(
        {
          height: tab.isOpen ? 50 : 44,
          gap: 16,
          pad: [0, 14, 0, 22],
          size: 18,
          round: [6, 6, 0, 0],
          color: tab.isOpen ? LIT : "#dac6a1",
          border: "#b08c4e",
          sides: [1, 1, 0, 1],
          fill: fade(tab.isOpen ? ["#953323", "#541915"] : ["#41423a", "#1e2523"]),
          hover: tab.isOpen ? {} : { fill: "#4b4c43" },
        },
        label(tab.title, { italic: tab.isPreview }),
        tab.close({ color: GOLD }),
      ),
    );

    yield* ui.settings((s) =>
      board(
        col(
          { width: s.isNarrow ? 210 : 316, pad: [18, 24, 24, s.isNarrow ? 16 : 34] },
          !s.isPanel && row({ height: 24, movesWindow: true }, studsOfWindow()),
          title("Settings", 28, { height: 44 }),
          rule({ height: 30 }),
          s.search({ height: 40, size: 16, color: "#d7c7a4" }),
          s.pages({ grow: true, pad: [12, 0, 0, 0] }),
          row(s.back(plate, words("Back to notes"))),
        ),
        col(
          { grow: true, pad: [26, s.isNarrow ? 16 : 40, 22, 10] },
          sheet(
            { grow: true },
            col(
              { pad: [44, s.isNarrow ? 30 : 90, 20, s.isNarrow ? 30 : 80] },
              row({ spread: "between" }, label(s.title, { font: TITLES, bold: true, size: s.isNarrow ? 23 : 40 }), s.scopes),
              s.page({ grow: true, pad: [18, 0, 0, 0] }),
            ),
          ),
        ),
      ),
    );
    yield* ui.settingsPage({ height: 41, size: 18, color: PALE }, (page) =>
      row(
        {
          height: 38,
          pad: [0, 16],
          round: 3,
          color: page.isOpen ? LIT : PALE,
          border: page.isOpen ? "#bd8742" : undefined,
          fill: page.isOpen ? crimson : undefined,
          hover: page.isOpen ? {} : { fill: "#26363a" },
        },
        label(page.title, { grow: true }),
      ),
    );
    yield* ui.setting({ height: 52, size: 18, bold: false });
    yield* ui.settingTitle({ size: 20, bold: true, color: RUBY, font: TITLES });
    yield* ui.settingGroup({ border: "#956233", sides: [1, 0, 0, 0], round: 0 });
    yield* ui.controls({
      button: { ...button, height: 32, size: 15, selected: { fill: RUBY, bold: true } },
      field: { fill: "#f8e8c6", border: "#8c6230", round: 2, height: 34, size: 16, color: INK, focus: { border: RUBY } },
      switch: { fill: "#7e6c55", color: "#fff6e4", selected: { fill: "#7a231b" } },
      slider: { fill: "#956233", color: "#7a231b", knob: { width: 17, height: 17, round: 9, fill: "#7a231b", border: "#f3dca8" } },
    });

    yield* ui.popup((popup) => sheet({ pad: popup.kind === "search" ? 16 : 14 }, popup.body));
    yield* ui.result({ size: 18, round: 0, selected: { fill: fade(["#872c1e", "#631d12"]), color: "#fff3dc" }, hover: { fill: "#d9b678" } });
    yield* ui.menu({
      fill: fade(["#f0d9a5", "#e2c284"]),
      color: "#3a2413",
      border: "#8a5a2c",
      sides: 2,
      round: 3,
      size: 16,
      selected: { fill: fade(["#872c1e", "#631d12"]), color: "#fff3dc", round: 1 },
    });
    yield* ui.tip({ fill: "#1a2529", color: "#f0d9a5", border: "#a9843f", round: 2, size: 14 });
    yield* ui.button({ round: 3, hover: { fill: "#d9b678" }, pressed: { fill: "#c79f5c" } });
  },
});
