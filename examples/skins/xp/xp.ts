import { box, type BoxStyle, type ButtonStyle, type Child, clock, col, type Color, type Command, type Drawing, fade, image, label, row, skin, type Toggle } from "rnote/skin";

const meadow = image("meadow.jpg");
const picture = (name: string) => image(`${name}.png`, { fit: "contain" });
const art = {
  note: picture("note"),
  write: picture("write"),
  folder: picture("folder"),
  search: picture("search"),
  gear: picture("gear"),
  back: picture("back"),
  forward: picture("forward"),
  close: picture("close"),
  fold: picture("fold"),
  unfold: picture("unfold"),
};
const icon = (name: keyof typeof art, side: number, style: BoxStyle = {}) =>
  box({ width: side, height: side, fill: art[name], ...style });

const FACE = "#ece9d8";
const LINK = "#215dc6";
const BUTTON: ButtonStyle = {
  round: 3,
  border: "#003c74",
  fill: fade(["#ffffff", "#e5e2d3"]),
  hover: { fill: fade(["#fff7e0", "#fbd58a"]) },
  pressed: { fill: "#dedbca" },
};
const titleBar = fade([
  ["#0958d8", 0],
  ["#3a93ff", 0.09],
  ["#0a62ee", 0.2],
  ["#0355e0", 0.5],
  ["#0262f2", 0.86],
  ["#0347c4", 1],
]);

const captionStyle = (from: Color, to: Color): BoxStyle => ({
  width: 22,
  height: 22,
  round: 3,
  border: "#ffffff",
  fill: fade([from, to]),
});
const RED = captionStyle("#ee8a6a", "#d0401c");
const cross = () => icon("close", 16, { at: { left: 2, top: 2 } });

/** One of the three buttons at the right of a title. */
const caption = (press: Command, style: BoxStyle, ...inside: Child[]) =>
  box(
    {
      ...style,
      press,
      hover: { opacity: 0.86 },
      pressed: { opacity: 0.68 },
    },
    ...inside,
  );

const BLUE = captionStyle("#5a8ff0", "#2456d6");
const captions = () =>
  row(
    { gap: 3 },
    caption("minimize-window", BLUE, box({ at: { left: 4, bottom: 4 }, width: 8, height: 3, fill: "#ffffff" })),
    caption(
      "zoom-window",
      BLUE,
      box({ at: { left: 4, top: 4 }, width: 12, height: 12, border: "#ffffff", sides: [3, 1, 1, 1] }),
    ),
    caption("close-window", RED, cross()),
  );

/** A window with its blue frame, round `body`. */
const frame = (title: string, style: BoxStyle, body: Drawing, buttons: Drawing, movesWindow = true) =>
  col(
    { round: [8, 8, 0, 0], fill: "#0b4fd8", shadow: true, ...style },
    row(
      { height: 30, pad: [0, 5, 0, 7], gap: 7, round: [7, 7, 0, 0], fill: titleBar, movesWindow },
      icon("write", 17),
      label(title, { grow: true, font: "Trebuchet MS", bold: true, size: 14, color: "#ffffff" }),
      buttons,
    ),
    box({ grow: true, pad: [0, 4, 4, 4] }, body),
  );

/** The desktop with `front` on it, and the bar at the bottom. */
const desktop = (title: string, vault: string, front: Drawing) =>
  box(
    { fill: meadow },
    col(
      { at: { left: 18, top: 44 }, width: 108, gap: 26, align: "center" },
      shortcut("folder", vault, "open-finder"),
      shortcut("gear", "Settings", "toggle-settings"),
    ),
    front,
    row(
      {
        at: { left: 0, right: 0, bottom: 0 },
        height: 34,
        align: "stretch",
        fill: fade([["#1f4fc0", 0], ["#4a8af8", 0.08], ["#2a63e0", 0.2], ["#245edb", 0.85], ["#1a47b0", 1]]),
      },
      row(
        {
          width: 112,
          gap: 8,
          pad: [0, 14],
          round: [0, 10, 10, 0],
          fill: fade([["#2f7a2c", 0], ["#6cc05a", 0.1], ["#3c9a38", 0.28], ["#3a9636", 0.8], ["#256b24", 1]]),
          press: "open-finder",
          hover: { opacity: 0.9 },
          pressed: { opacity: 0.75 },
        },
        icon("write", 20),
        label("start", { font: "Trebuchet MS", bold: true, italic: true, size: 20, color: "#ffffff" }),
      ),
      row({ grow: true, pad: [4, 14] }, task(title)),
      row(
        { pad: [0, 16], border: "#0a3c94", sides: [0, 0, 0, 1], fill: fade([["#0d6fd0", 0], ["#36a6f6", 0.1], ["#1489e6", 0.4], ["#0f78d0", 1]]) },
        clock({ color: "#ffffff", size: 12 }),
      ),
    ),
  );

const task = (title: string) =>
  row(
    { width: 210, height: 26, gap: 7, pad: [0, 9], round: 3, fill: fade(["#173f97", "#2354bd"]), border: "#123482" },
    icon("write", 16),
    label(title, { grow: true, size: 12, color: "#ffffff" }),
  );

const shortcut = (name: keyof typeof art, text: string, press: Command) =>
  col(
    { width: 100, gap: 6, pad: [5, 3], round: 3, align: "center", press, hover: { fill: "#2f66c8" } },
    icon(name, 38),
    label(text, { size: 12, color: "#ffffff" }),
  );

/** A blue box of the task pane that folds. */
const fold = (title: string, open: Toggle, style: BoxStyle, ...inside: Child[]) =>
  col(
    open.isOn ? style : {},
    row(
      { height: 27, pad: [0, 6, 0, 13], round: [4, 4, 0, 0], fill: fade(["#ffffff", "#c9d6f8"], { to: "right" }), press: open, hover: { color: "#428eff" }, color: LINK },
      label(title, { grow: true, bold: true, size: 12 }),
      icon(open.isOn ? "fold" : "unfold", 17),
    ),
    open.isOn && col({ grow: style.grow, pad: [8, 12, 10, 12], fill: "#d6dff7", border: "#ffffff", sides: [0, 1, 1, 1] }, ...inside),
  );

const link = (name: keyof typeof art, text: string, press: Command) =>
  row(
    { height: 26, gap: 9, press, color: LINK, hover: { color: "#428eff" } },
    icon(name, 17),
    label(text, { size: 12 }),
  );

/** The blue ground at the left of a window. */
const pane = (...inside: Child[]) =>
  col({ width: 236, pad: [13, 12], gap: 14, fill: fade(["#7ba2e7", "#6375d6"]) }, ...inside);

const tool = (name: keyof typeof art, text: string, press: Command) =>
  row(
    {
      height: 32,
      gap: 7,
      pad: [0, 9, 0, 6],
      round: 3,
      border: FACE,
      press,
      hover: { border: "#cfcbb8", fill: fade(["#ffffff", "#f0eee2"]) },
      pressed: { border: "#b8b49f", fill: "#dedbca" },
      disabled: { opacity: 0.42 },
    },
    icon(name, 22),
    text !== "" && label(text, { size: 12 }),
  );
const letter = (text: string, style: BoxStyle, press: Command, ...more: Child[]) =>
  row(
    {
      width: 28,
      height: 28,
      spread: "center",
      round: 3,
      border: FACE,
      press,
      hover: { border: "#cfcbb8", fill: "#ffffff" },
      pressed: { border: "#b8b49f", fill: "#dedbca" },
      disabled: { opacity: 0.42 },
    },
    label(text, { font: "Georgia", size: 17, pad: [0, 3], ...style }),
    ...more,
  );
const line = () => box({ width: 1, height: 26, fill: "#cdc9b7" });

const toolbar = () =>
  row(
    { height: 42, gap: 5, pad: [0, 6], border: "#d5d1bf", sides: [0, 0, 1, 0] },
    tool("back", "Back", "go-back"),
    tool("forward", "", "go-forward"),
    line(),
    tool("write", "New note", "new-note"),
    tool("search", "Search", "open-finder"),
    tool("folder", "Folders", "toggle-sidebar"),
    line(),
    letter("B", { bold: true }, "bold"),
    letter("I", { italic: true }, "italic"),
    letter("S", {}, "strikethrough", box({ at: { left: 6, right: 6, top: 13 }, height: 1, fill: "#101010" })),
  );

const address = (vault: string, path: string) =>
  row(
    { height: 31, gap: 9, pad: [0, 8], border: "#d5d1bf", sides: [0, 0, 1, 0] },
    label("Address", { size: 12, color: "#7b7868" }),
    row(
      { grow: true, height: 22, gap: 7, pad: [0, 6], fill: "#ffffff", border: "#7f9db9" },
      icon("folder", 16),
      label([vault, ...path.split("/")].filter(Boolean).join("  /  "), { grow: true, size: 12 }),
    ),
  );

/** A window on a green meadow, in the style of the year 2001. */
export const xp = skin("Windows XP", {
  options: { desktop: false },

  *setup(ui, options) {
    yield* ui.theme({
      base: "Paper",
      mode: "light",
      light: { text: "#101010", muted: "#5d5b52", accent: "#316ac5", page: "#ffffff", sidebar: "#d6dff7", line: "#d5d1bf" },
      textFont: "Tahoma",
      windowFont: "Tahoma",
      headingFont: "Trebuchet MS",
      textSize: 16,
      lineHeight: 1.7,
      lineWidth: 690,
      radius: 3,
    });
    yield* ui.noteText({
      gap: 20,
      folds: "hover",
      title: { size: 36, border: "#b9c8ea" },
      heading: { bold: true, color: "#003399" },
      heading2: { size: 24, space: 16 },
      quote: { font: "Georgia", italic: true, color: "#2c2a1e", fill: "#ffffe1", border: "#d8cf8e", sides: 1, indent: 22 },
      done: { color: "#5d5b52" },
      task: { color: "#21a121", fill: "#ffffff", border: "#1c5180", round: 0, size: 15, indent: 29, space: 8 },
      code: { fill: "#f5f4ec", border: "#d5d1bf", size: 13 },
    });
    yield* ui.plot({
      colors: ["#316ac5", "#e68b2c", "#3a9636", "#c8391b", "#7a5cc0", "#1489a6", "#a8791c", "#6d7a94"],
      ramp: ["#d6dff7", "#6f9bea", "#0b3d9c"],
      flames: ["#bcd2f8", "#ffd9a0", "#c6e6b8", "#f6c0ae", "#d8cdf2", "#b8e0e8", "#f3e3a8", "#d3d9e6"],
    });

    /** `front` on the desktop, or in all of the window when it is small. */
    const place = (title: string, vault: string, isSmall: boolean, body: Drawing) => {
      if (!options.desktop || isSmall) return frame(title, { round: 0 }, body, captions());
      const at = { left: 146, top: 44, right: 56, bottom: 70 };
      return desktop(title, vault, frame(title, { at }, body, captions()));
    };

    yield* ui.window((w) => {
      const title = w.title === "" ? "rnote" : `${w.title} - rnote`;
      const name = w.path.split("/").at(-1);
      const body = col(
        { fill: FACE },
        toolbar(),
        address(w.vault, w.path),
        row(
          { grow: true, align: "stretch" },
          w.hasSidebar &&
            pane(
              fold(w.vault, w.toggle("files"), { grow: true }, w.files({ grow: true })),
              fold(
                "Note Tasks",
                w.toggle("tasks"),
                {},
                link("write", "Create a new note", "new-note"),
                link("search", "Search all notes", "open-finder"),
                link("gear", "Settings", "toggle-settings"),
              ),
              w.path !== "" &&
                fold(
                  "Details",
                  w.toggle("details"),
                  {},
                  label(name ?? "", { size: 12, bold: true, height: 20 }),
                  label(name?.endsWith(".md") ? "Markdown document" : "Document", { size: 12, height: 20 }),
                ),
            ),
          col(
            { grow: true, pad: [5, 5, 4, 5] },
            w.tabs({ height: 28, align: "end" }),
            box({ grow: true, fill: "#ffffff", border: "#919b9c" }, w.note),
          ),
          w.hasPanel && col({ width: 300, pad: [5, 5, 4, 0] }, w.panel({ grow: true, border: "#919b9c" })),
        ),
        row({ height: 24, pad: [0, 9], gap: 20, border: "#d5d1bf", sides: [1, 0, 0, 0], size: 12 }, label("Ready"), w.status({ grow: true })),
      );
      return place(title, w.vault, w.isNarrow, body);
    });

    yield* ui.note((note) =>
      box(
        note.body({ pad: [22, 0, 0, 0] }),
        box({ at: { top: 0, right: 0, bottom: 0 }, width: 17, fill: "#f3f2ec" }, note.scroll({ round: 2, color: "#b9cdf8" })),
      ),
    );

    yield* ui.file({ height: 27, size: 12 }, (file) =>
      row(
        { gap: 8, pad: [0, 0, 0, file.depth * 14] },
        icon(file.isFolder ? "folder" : "note", 16),
        label(file.title, {
          pad: [2, 5],
          color: file.isOpen ? "#ffffff" : LINK,
          fill: file.isOpen ? "#316ac5" : undefined,
          hover: file.isOpen ? {} : { color: "#428eff" },
        }),
        !file.isFolder && file.count > 0 && box({ grow: true }),
        !file.isFolder && file.count > 0 && label(file.isUnfolded ? "\u2212" : "+", { pad: [0, 8], color: LINK }),
      ),
    );

    yield* ui.tab((tab) =>
      row(
        {
          height: tab.isOpen ? 28 : 25,
          gap: 8,
          pad: [0, 8],
          size: 12,
          round: [3, 3, 0, 0],
          fill: tab.isOpen ? "#ffffff" : fade(["#ffffff", "#ecebe5"]),
          border: "#919b9c",
          sides: [1, 1, 0, 1],
        },
        tab.isOpen && box({ at: { top: -1, left: -1, right: -1 }, height: 3, round: [3, 3, 0, 0], fill: "#ffc73c" }),
        icon("note", 15),
        label(tab.title, { italic: tab.isPreview }),
        tab.close(),
      ),
    );

    yield* ui.settings((s) => {
      const title = `${s.title} - Settings`;
      const body = col(
        { fill: FACE, pad: [16, 16, 12, 16] },
        s.pages({ flow: "row" }),
        box({ grow: true, fill: "#ffffff", border: "#919b9c", pad: [10, 18, 0, 18] }, s.page),
        row(
          { pad: [12, 0, 0, 0], gap: 10 },
          s.search({ width: 210, size: 12 }),
          s.scopes,
          box({ grow: true }),
          row({ ...BUTTON, width: 86, height: 26, spread: "center", press: "toggle-settings" }, label("OK", { size: 12 })),
        ),
      );
      // A dialog has one button at its end, which closes only the dialog.
      const close = row({ gap: 3 }, caption("toggle-settings", RED, cross()));
      return s.isPanel ? frame(title, {}, body, close, false) : place(title, s.vault, true, body);
    });
    yield* ui.settingsPage({ height: 28 }, (page) =>
      row(
        {
          height: page.isOpen ? 28 : 25,
          pad: [0, 14],
          size: 12,
          round: [3, 3, 0, 0],
          fill: page.isOpen ? "#ffffff" : fade(["#ffffff", "#ecebe5"]),
          border: "#919b9c",
          sides: [1, 1, 0, 1],
        },
        page.isOpen && box({ at: { top: -1, left: -1, right: -1 }, height: 3, round: [3, 3, 0, 0], fill: "#ffc73c" }),
        label(page.title),
      ),
    );
    yield* ui.setting({ height: 40, size: 13, bold: false });
    yield* ui.settingTitle({ size: 13, bold: false, color: "#003399" });
    yield* ui.settingGroup({ title: "border", border: "#bcc7d8", round: 4 });
    yield* ui.controls({
      button: { ...BUTTON, height: 25, size: 12, selected: { bold: true, border: "#e68b2c" } },
      field: { fill: "#ffffff", border: "#7f9db9", round: 0, height: 24, size: 12, focus: { border: "#316ac5" } },
      switch: { mark: "check", size: 15, round: 0, border: "#1c5180", color: "#21a121", fill: fade(["#dcdcd7", "#ffffff"]) },
      slider: {
        fill: "#aeb9cc",
        color: "#003399",
        knob: { width: 11, height: 21, round: 2, border: "#1c5180", fill: fade(["#ffffff", "#c1d2f5"]) },
      },
    });

    yield* ui.popup((popup) =>
      frame(popup.kind === "search" ? "Search notes" : "rnote", {}, box({ fill: FACE }, popup.body), popup.close(RED, cross()), false),
    );
    yield* ui.result({ size: 13, round: 0, selected: { fill: "#316ac5", color: "#ffffff" }, hover: { fill: "#c9d8f4" } });
    yield* ui.menu({
      fill: "#ffffff",
      color: "#000000",
      border: "#aca899",
      round: 0,
      font: "Tahoma",
      size: 12,
      selected: { fill: "#316ac5", color: "#ffffff", round: 0 },
    });
    yield* ui.tip({ fill: "#ffffe1", color: "#000000", border: "#000000", round: 0, font: "Tahoma", size: 11 });
    yield* ui.button({ round: 3, hover: { fill: "#ffffff" }, pressed: { fill: "#dedbca" } });
  },
});
