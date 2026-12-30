import { type Agent, box, type BoxStyle, type Child, col, type Color, type Command, type Drawing, fade, image, label, type LabelStyle, row, skin } from "rnote/skin";
import { labLook } from "./lab";

const picture = (name: string) => image(`${name}.png`, { fit: "contain" });
const tile = (name: string) => image(`${name}.png`, { fit: "tile" });
const gingham = tile("gingham");
const stitch = tile("stitch");
const clouds = image("clouds.png", { fit: "stretch" });
const art = {
  back: picture("back"),
  confetti: picture("confetti"),
  earLeft: picture("ear-left"),
  earRight: picture("ear-right"),
  file: picture("file"),
  fileOpen: picture("file-open"),
  find: picture("find"),
  fold: picture("fold"),
  folder: picture("folder"),
  glint: picture("glint"),
  heart: picture("heart"),
  hello: picture("hello"),
  hooves: picture("hooves"),
  lock: picture("lock"),
  lockOpen: picture("lock-open"),
  mobile: picture("mobile"),
  moon: picture("moon"),
  nap: picture("nap"),
  paint: picture("paint"),
  peek: picture("peek"),
  plus: picture("plus"),
  search: picture("search"),
  settings: picture("settings"),
  sleep: picture("sleep"),
  sparkles: picture("sparkles"),
  star: picture("star"),
  unfold: picture("unfold"),
};
const stars = {
  pals: { done: picture("star-done"), open: picture("star-open") },
  moon: { done: picture("star-nap-done"), open: picture("star-nap-open") },
};
const pets = [picture("cub"), picture("kitten"), picture("bunny"), picture("frog")];

const ROUND = "Arial Rounded MT Bold";
const INK = "#392955";
const MUTED = "#695581";
const VIOLET = "#7952c7";
const PINK = "#ffb6d5";
const PALE = "#e6d8ff";
const WHITE = "#ffffff";
const LINE = "#dfd4f1";

const icon = (name: keyof typeof art, width: number, height = width, style: BoxStyle = {}) =>
  box({ width, height, fill: art[name], ...style });
const round = (text: string, size: number, style: LabelStyle = {}) => label(text, { font: ROUND, size, ...style });
const small = (text: string) => label(text, { size: 13, bold: true, spacing: 1.2, color: PALE, height: 24, pad: [0, 13] });

/** A soft button with an edge under it. */
const pillow = (height: number): BoxStyle => ({
  height,
  round: height / 2,
  pad: [0, 0, 4, 0],
  fill: "#e07fab",
  hover: { fill: "#f093bd" },
});
const puff = (height: number, ...inside: Child[]) =>
  row(
    { grow: true, height: height - 4, round: height / 2 - 2, spread: "center", gap: 12, color: INK, border: "#ffe9f2", fill: fade(["#ffe0ec", PINK]) },
    ...inside,
  );

const dot = (press: Command, fill: Color) =>
  box({ width: 13, height: 13, round: 7, fill, press, hover: { opacity: 0.8 }, pressed: { opacity: 0.6 } });
const dots = () => row({ gap: 9, height: 13 }, dot("close-window", "#ff8eaa"), dot("minimize-window", "#ffda90"), dot("zoom-window", "#96e5c6"));

/** Hides or shows the list of notes. */
const listSwitch = () =>
  row(
    { width: 30, height: 27, spread: "center", round: 7, press: "toggle-sidebar", hover: { fill: "#7a56bb" }, pressed: { opacity: 0.6 } },
    box({ width: 18, height: 14, round: 4, border: PALE }, box({ at: { left: 5, top: 0, bottom: 0 }, width: 1, fill: PALE })),
  );

/** A pet for each agent by its name. Two of them share one only when there are more than four. */
const petsOf = (agents: readonly Agent[]) => {
  const taken: number[] = [];
  for (const { name } of agents) {
    let at = [...name].reduce((sum, letter) => (sum * 31 + letter.charCodeAt(0)) % 9973, 7) % pets.length;
    while (taken.length < pets.length && taken.includes(at)) at = (at + 1) % pets.length;
    taken.push(at);
  }
  return taken.map((at) => pets[at]);
};

type Tasks = { readonly done: number; readonly total: number };

/** A soft bag with a pig, the clouds at night, or small pigs in a lab. */
export const piggy = skin("Piggy", {
  options: { look: ["pals", "moon", "lab"] },

  *setup(ui, options) {
    if (options.look === "lab") return yield* labLook(ui);
    const isMoon = options.look === "moon";
    const star = stars[options.look];
    const corner = isMoon ? 30 : 38;

    const sky = (style: BoxStyle, isPlain: boolean, ...inside: Child[]) =>
      box(
        { ...style, fill: fade(isMoon ? ["#422672", "#6445a6", "#53368e"] : ["#5b3a99", "#6942aa", "#61419e"]), color: WHITE },
        !isMoon && !isPlain && box({ at: { left: 0, top: 0, right: 0, bottom: 0 }, fill: gingham }),
        row({ align: "stretch" }, ...inside),
      );

    /** The sheet for the note. Clouds or a seam go along its bottom. */
    const paper = (...inside: Child[]) =>
      box(
        { grow: true, round: corner, fill: isMoon ? "#50378b" : "#caacf4", pad: [0, 0, isMoon ? 0 : 6, 0] },
        box(
          { round: corner, color: INK, fill: fade(isMoon ? ["#faf7ff", "#f6f1ff", "#efe6ff"] : ["#faf7ff", "#fff9fe", "#f6eeff"]) },
          isMoon && box({ at: { left: 0, right: 0, bottom: 0 }, height: 190, fill: clouds, round: [0, 0, corner, corner] }),
          ...inside,
        ),
      );
    const seam = (...inside: Child[]) =>
      row(
        { height: 52, gap: 10, pad: [0, corner] },
        !isMoon && icon("heart", 18, 17),
        box({ grow: true, height: 3, fill: isMoon ? undefined : stitch }),
        ...inside,
        !isMoon && icon("heart", 18, 17),
      );

    /** A star for each task, or a bar when there are many. */
    const count = ({ done, total }: Tasks, size: number) => {
      const width = 6 * (size + 6);
      return total <= 6
        ? row({ gap: 6, spread: "center" }, ...Array.from({ length: total }, (_, i) => box({ width: size, height: size, fill: i < done ? star.done : star.open })))
        : box(
            { width, height: 12, round: 6, fill: WHITE, border: "#c1ace6" },
            done > 0 && box({ at: { left: 0, top: 0, bottom: 0 }, width: Math.max(10, Math.round(((width - 2) * done) / total)), round: 5, fill: isMoon ? "#ff9bc8" : "#ffcb5c" }),
          );
    };
    const words = ({ done, total }: Tasks) => (done === total ? "All done!" : `${done} of ${total} tasks`);

    /** What lives at the right of the note. */
    const friend = (tasks: Tasks): Drawing =>
      isMoon
        ? box(
            { width: 330 },
            icon("mobile", 180, 190, { at: { top: 0, right: 40 } }),
            icon("moon", 74, 76, { at: { bottom: 262, right: 62 } }),
            icon("sparkles", 330, 118, { at: { bottom: 170, right: 0 } }),
            icon("nap", 300, 190, { at: { bottom: tasks.total > 0 ? 62 : 24, right: 26 } }),
            tasks.total > 0 &&
              row({ at: { bottom: 26, right: 20 }, width: 312, spread: "center", gap: 10 }, count(tasks, tasks.total > 6 ? 20 : 24), round(words(tasks), 17, { color: "#51406b" })),
          )
        : col(
            { width: 340, spread: tasks.total > 0 ? "center" : "end" },
            tasks.total > 0
              ? box(
                  { width: 316, height: 420 },
                  icon("confetti", 315, 204, { at: { left: 0, top: 0 } }),
                  icon(tasks.done > 0 ? "star" : "hello", 286, 286, { at: { left: 14, top: 22 } }),
                  box(
                    { at: { left: 20, top: 306 }, width: 276, height: 106, round: 40, fill: "#d6baf7", pad: [0, 0, 5, 0] },
                    col(
                      { round: 40, border: WHITE, fill: fade(["#f3e8ff", "#e6d3fe"]), spread: "center", align: "center", gap: 9 },
                      count(tasks, 30),
                      round(words(tasks), 20),
                    ),
                  ),
                )
              : icon("sleep", 236, 170, { at: { right: 62, bottom: 0 } }),
          );

    yield* ui.theme({
      base: "Paper",
      mode: "light",
      light: { text: INK, muted: MUTED, accent: VIOLET, page: "#faf7ff", sidebar: "#f3ebff", line: LINE },
      textFont: "Avenir Next",
      windowFont: "Avenir Next",
      headingFont: ROUND,
      textSize: 20,
      lineHeight: 1.7,
      lineWidth: 640,
      radius: 12,
    });
    yield* ui.noteText({
      align: "left",
      gap: 24,
      folds: "hover",
      title: { size: 48 },
      heading: { bold: false },
      heading2: { size: 29, space: 22 },
      quote: { italic: true, color: "#644882", border: "#ed94bd", indent: 22 },
      done: { color: "#75628c" },
      task: { color: VIOLET, border: "#ab94d4", fill: WHITE, round: 8, size: 24, indent: 38, space: 12 },
      code: { fill: "#efe6ff", round: 14, size: 15 },
    });
    yield* ui.plot({
      colors: [VIOLET, "#e06a9d", "#c98a1c", "#2f8f7a", "#4f74c9", "#a24fb3", "#b8573f", "#6d6480"],
      ramp: ["#f3e8ff", "#b98ae0", "#5b3a99"],
      flames: ["#ffc3dc", "#d9c7ff", "#ffe2a0", "#bfe8d6", "#f5b8b0", "#c5d6ff", "#e9b7ec", "#ffd3b0"],
    });

    yield* ui.window((w) => {
      const pet = petsOf(w.agents);
      const more = w.agents.length - 3;
      return sky(
        {},
        false,
        w.hasSidebar &&
          col(
            { width: 302, pad: [19, 20, 20, 20] },
            box({ height: 59, pad: [0, 0, 32, 6], movesWindow: true }, row({ height: 27, spread: "between" }, dots(), listSwitch())),
            w.search(
              { height: 45, round: 23, pad: [0, 16], gap: 12, fill: isMoon ? "#3a2368" : "#4a2e82", border: "#876cb9", hover: { border: PALE } },
              icon("search", 24),
              label("Search notes", { grow: true, size: 16, color: PALE }),
            ),
            box({ height: 15 }),
            w.newNote(pillow(50), puff(50, icon("plus", 24), round("New note", 18))),
            box({ height: 22 }),
            small("NOTES"),
            w.files({ grow: true, pad: [4, 0, 8, 0] }),
            w.agents.length > 0 &&
              col(
                { pad: [16, 0, 8, 0], border: "#8a6cc0", sides: [1, 0, 0, 0] },
                small("CONNECTED"),
                ...w.agents.slice(0, 3).map((agent, i) =>
                  row(
                    { height: 62, gap: 14, pad: [0, 12], round: 20, press: { open: agent.path }, hover: { fill: "#7a56bb" } },
                    box({ width: 46, height: 46, fill: pet[i] }),
                    col(
                      { grow: true, gap: 1 },
                      round(agent.name, 18),
                      label(`${agent.last === "edit" ? "Wrote in" : "Read"} ${agent.title}`, { size: 15, color: "#f0e8ff" }),
                    ),
                  ),
                ),
                more > 0 && label(`and ${more} more`, { size: 14, color: PALE, pad: [0, 13] }),
              ),
            w.openSettings(
              { height: 44, round: 22, pad: [0, 14], gap: 14, hover: { fill: "#7a56bb" } },
              icon("settings", 24),
              label("Settings", { grow: true, size: 18, bold: true }),
            ),
          ),
        col(
          { grow: true, pad: [10, 22, 20, w.hasSidebar ? 0 : 22] },
          row(
            { height: 66, align: "end", gap: 18, pad: [0, corner] },
            !w.hasSidebar && box({ pad: [0, 0, 15, 0] }, row({ height: 27, gap: 12 }, dots(), listSwitch())),
            w.tabs({ grow: true, height: 66, gap: 6, align: "end" }),
          ),
          paper(
            col(
              row(
                { grow: true, align: "stretch" },
                w.note({ grow: true, pad: [isMoon ? 24 : 30, 0, 0, w.isWide ? 44 : 0] }),
                w.hasPanel
                  ? col({ width: w.isWide ? 330 : 270, pad: [28, 28, 0, 0] }, box({ grow: true, round: 24, pad: 16, fill: "#faf7ff", border: LINE }, w.panel))
                  : w.isWide && friend(w.tasks),
              ),
              (!isMoon || !w.isWide || w.hasPanel) &&
                seam(
                  ...((w.hasPanel || !w.isWide) && w.tasks.total > 0
                    ? [count(w.tasks, 22), round(words(w.tasks), 16, { color: MUTED }), !isMoon && box({ width: 26, height: 3, fill: stitch })]
                    : []),
                ),
            ),
          ),
        ),
      );
    });

    yield* ui.note((note) =>
      box(
        note.body({ pad: [0, 40, 0, 46] }),
        box({ at: { top: 24, right: 14, bottom: 14 }, width: 8 }, note.scroll({ round: 4, color: "#cbb3ee" })),
      ),
    );

    yield* ui.file({ height: 49, size: 18, color: WHITE }, (file) => {
      const inside = row(
        { grow: true, gap: 14, pad: [0, 12, 0, 14 + file.depth * 16] },
        icon(file.isFolder ? "folder" : file.isSecret ? (file.isOpen ? "lockOpen" : "lock") : file.isOpen ? "fileOpen" : "file", 24),
        label(file.title, { grow: true, bold: file.isOpen }),
        file.isFolder && icon(file.isUnfolded ? "unfold" : "fold", 18),
        file.isOpen && (isMoon ? icon("glint", 17) : icon("sleep", 61, 44)),
      );
      if (!file.isOpen) return box({ height: 44, round: 22, hover: { fill: "#7a56bb" } }, inside);
      return isMoon
        ? box({ height: 44, round: 16, fill: "#e8dcff", color: INK }, inside)
        : box({ height: 48, round: 24, fill: "#bb8de2", pad: [0, 0, 4, 0], color: INK }, box({ round: 22, border: WHITE, fill: fade([WHITE, "#f2dbff"]) }, inside));
    });

    yield* ui.tab((tab) =>
      box(
        { height: 66, pad: [tab.isOpen ? 11 : 15, 0, tab.isOpen ? 0 : 7, 0] },
        tab.isOpen && !isMoon && icon("earLeft", 40, 31, { at: { left: 14, top: 0 } }),
        tab.isOpen && !isMoon && icon("earRight", 40, 31, { at: { right: 14, top: 0 } }),
        row(
          {
            height: tab.isOpen ? 55 : 44,
            gap: 12,
            pad: [0, 16, 0, 18],
            round: tab.isOpen ? [26, 26, 0, 0] : 22,
            color: tab.isOpen ? INK : WHITE,
            fill: tab.isOpen ? "#faf7ff" : undefined,
            hover: tab.isOpen ? {} : { fill: "#7a56bb" },
          },
          icon(tab.isOpen ? "fileOpen" : "file", 22),
          label(tab.title, { size: 17, font: tab.isOpen ? ROUND : undefined, italic: tab.isPreview }),
          tab.close({ size: 22, color: tab.isOpen ? MUTED : PALE }),
        ),
      ),
    );

    yield* ui.settings((s) =>
      sky(
        // A picture has no round corners.
        s.isPanel ? { round: 26, border: "#b79ae0" } : {},
        s.isPanel,
        col(
          { width: s.isNarrow ? 230 : 302, pad: [26, 20, 28, 20] },
          !s.isPanel && row({ height: 52, align: "start", pad: [0, 6], movesWindow: true }, dots()),
          round("Settings", 31, { height: 54, pad: [0, 12] }),
          s.search({ height: 40, size: 16, pad: [0, 12] }),
          s.pages({ grow: true, pad: [12, 0, 0, 0] }),
          !isMoon && s.isWide && row({ height: 88, spread: "center" }, icon("peek", 135, 97, { at: { left: 64, top: 0 } })),
          s.back(pillow(50), puff(50, icon("back", 24), round("Back to notes", 18))),
          !isMoon && s.isWide && icon("hooves", 97, 26, { at: { left: 103, bottom: 63 } }),
        ),
        col(
          { grow: true, pad: [s.isPanel ? 22 : 76, 22, 20, 0] },
          paper(
            col(
              row(
                { grow: true, align: "stretch" },
                col(
                  { grow: true, pad: s.isNarrow ? [34, 30, 0, 34] : s.isPanel ? [44, 10, 0, 48] : [56, 40, 0, 90] },
                  row({ spread: "between" }, round(s.title, s.isNarrow ? 30 : 44), s.scopes),
                  s.page({ grow: true, pad: [18, 0, 0, 0] }),
                ),
                s.isWide &&
                  (isMoon
                    ? friend({ done: 0, total: 0 })
                    : col({ width: 330, spread: "center" }, box({ width: 316, height: 320 }, icon("confetti", 315, 204, { at: { left: 0, top: 0 } }), icon("paint", 286, 286, { at: { left: 14, top: 22 } })))),
              ),
              !isMoon && seam(),
            ),
          ),
        ),
      ),
    );
    yield* ui.settingsPage({ height: 44, size: 18, color: WHITE }, (page) =>
      row(
        { height: 42, pad: [0, 16, 0, 20], round: 21, color: page.isOpen ? INK : WHITE, fill: page.isOpen ? PALE : undefined, hover: page.isOpen ? {} : { fill: "#7a56bb" } },
        label(page.title, { grow: true, bold: true }),
        page.isOpen && icon("glint", 20),
      ),
    );
    yield* ui.setting({ height: 60, size: 18, bold: true, border: LINE, sides: [0, 0, 1, 0] });
    yield* ui.settingTitle({ size: 20, font: ROUND, color: VIOLET });
    yield* ui.settingGroup({ sides: 0, round: 0 });
    yield* ui.controls({
      button: {
        height: 38,
        size: 16,
        round: 14,
        fill: "#e8def9",
        color: "#5b4775",
        hover: { fill: "#dccdf6" },
        pressed: { fill: "#cdb9f0" },
        selected: { fill: WHITE, color: "#6a41bd", border: "#c9b4ee", bold: true },
      },
      field: { fill: WHITE, border: "#cebde9", round: 14, height: 40, size: 16, color: INK, focus: { border: VIOLET } },
      switch: { fill: "#c3b3dd", color: WHITE, selected: { fill: VIOLET } },
      slider: { fill: "#e3d7f8", color: VIOLET, knob: { width: 24, height: 24, round: 12, fill: WHITE, border: VIOLET } },
    });

    yield* ui.popup((popup) => {
      const pad = popup.kind === "search" ? 14 : 12;
      if (popup.kind !== "search" || isMoon) return box({ fill: "#faf7ff", color: INK, border: WHITE, round: 28, pad }, popup.body);
      return box(
        { color: INK, pad: [82, 22, 26, 22] },
        icon("find", 150, 150, { at: { top: 0, right: 84 } }),
        box({ fill: "#faf7ff", border: WHITE, round: 28, shadow: true, pad }, popup.body),
        icon("hooves", 104, 28, { at: { top: 72, right: 107 } }),
      );
    });
    yield* ui.result({ size: 18, round: 16, selected: { fill: "#e7d8ff" }, hover: { fill: "#f1e8ff" } });
    yield* ui.menu({
      fill: "#faf7ff",
      color: INK,
      border: LINE,
      round: 16,
      size: 15,
      selected: { fill: "#e7d8ff", round: 11 },
    });
    yield* ui.tip({ fill: "#ffd3e5", color: INK, border: PINK, round: 12, bold: true });
    yield* ui.button({ round: 12, hover: { fill: "#e8def9", color: INK }, pressed: { fill: "#d9c9f5" } });
  },
});
