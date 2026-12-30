import { type Agent, box, type BoxStyle, type Child, col, type Color, type Command, image, label, type LabelStyle, row, type SkinUi } from "rnote/skin";

/** A picture that has a second file for dark mode. */
const picture = (name: string) => image({ light: `lab-${name}.png`, dark: `lab-${name}-dark.png` }, { fit: "contain" });
const art = {
  back: picture("back"),
  claude: picture("claude"),
  codex: picture("codex"),
  done: picture("done"),
  ears: picture("ears"),
  empty: picture("empty"),
  file: picture("file"),
  fold: picture("fold"),
  folder: picture("folder"),
  full: picture("full"),
  lock: picture("lock"),
  lockOpen: picture("lock-open"),
  look: picture("look"),
  nap: picture("nap"),
  open: picture("open"),
  plus: picture("plus"),
  settings: picture("settings"),
  tail: picture("tail"),
  unfold: picture("unfold"),
};
const scene = {
  degree: picture("scene-degree"),
  flask: picture("scene-flask"),
  pipette: picture("scene-pipette"),
  poster: picture("scene-poster"),
  scope: picture("scene-scope"),
  sleep: picture("scene-sleep"),
  thesis: picture("scene-thesis"),
};
/** The small things of the lab, by the middle of each from the left or the right and the top. */
const things = [
  { fill: picture("scene-paper"), left: 75, top: 310 },
  { fill: picture("scene-vessel"), left: 58, top: 669 },
  { fill: picture("scene-tip"), left: 469, top: 48 },
  { fill: picture("scene-helix"), left: 600, top: 70 },
  { fill: picture("scene-cell"), right: 44, top: 208 },
  { fill: picture("scene-tube"), left: 649, top: 470 },
  { fill: picture("scene-dish"), right: 168, top: 741 },
];

const ROUND = "Arial Rounded MT Bold";
const two = (light: `#${string}`, dark: `#${string}`): Color => ({ light, dark });
const RAISED = two("#ffffff", "#393343");
const OPEN = two("#ffffff", "#40384c");
const PILL = two("#dad0ea", "#4a3f57");
const PILL_HOVER = two("#cfc2e4", "#574a66");
const HOVER = two("#e2daef", "#332d3f");
const EDGE = two("#c9bfda", "#5f556e");

const icon = (name: keyof typeof art, size: number, style: BoxStyle = {}) => box({ width: size, height: size, fill: art[name], ...style });
const round = (text: string, size: number, style: LabelStyle = {}) => label(text, { font: ROUND, size, ...style });
const small = (text: string) => label(text, { size: 13, bold: true, spacing: 1, color: "#muted", height: 28, pad: [0, 13] });

const dot = (press: Command, fill: Color) =>
  box({ width: 13, height: 13, round: 7, fill, press, hover: { opacity: 0.8 }, pressed: { opacity: 0.6 } });
const dots = () => row({ gap: 8, height: 13 }, dot("close-window", "#e58f94"), dot("minimize-window", "#e8c170"), dot("zoom-window", "#86bb9d"));

/** Hides or shows the list of notes. */
const listSwitch = () =>
  row(
    { width: 30, height: 27, spread: "center", round: 7, press: "toggle-sidebar", hover: { fill: HOVER }, pressed: { opacity: 0.6 } },
    box({ width: 18, height: 14, round: 4, border: "#muted" }, box({ at: { left: 5, top: 0, bottom: 0 }, width: 1, fill: "#muted" })),
  );

/** A lamb is claude and a bunny is codex. The others are pigs. */
const face = ({ name }: Agent) => (name.startsWith("claude") ? art.claude : name.startsWith("codex") ? art.codex : art.done);

/** The pigs at work, behind the words. Each note has its own mix of them. */
const lab = (path: string, isWide: boolean): Child[] => {
  const mix = [...path].reduce((sum, letter) => (sum * 31 + letter.charCodeAt(0)) % 9973, 0);
  const pig = (name: keyof typeof scene, at: BoxStyle["at"]) => box({ at, width: 180, height: 140, fill: scene[name] });
  return [
    pig(mix % 2 ? "flask" : "pipette", { right: isWide ? 70 : 24, top: isWide ? 45 : 14 }),
    pig(mix % 3 ? "sleep" : "degree", { ...(isWide ? { left: 612 } : { right: 24 }), bottom: 14 }),
    isWide && pig(mix % 5 < 3 ? "scope" : "poster", { left: 712, top: 230 }),
    isWide && pig("thesis", { right: 30, top: 395 }),
    ...(isWide ? things : []).map(({ fill, left, right, top }) =>
      box({ at: { top: top - 22, ...(left ? { left: left - 22 } : { right: right! - 22 }) }, width: 44, height: 44, fill }),
    ),
  ];
};

/** A snout for each task, or a bar when there are many. */
const count = ({ done, total }: { readonly done: number; readonly total: number }) =>
  row(
    { gap: 12 },
    total <= 6
      ? row({ gap: 2 }, ...Array.from({ length: total }, (_, i) => icon(i < done ? "full" : "empty", 13)))
      : box(
          { width: 72, height: 6, round: 3, fill: PILL },
          done > 0 && box({ at: { left: 0, top: 0, bottom: 0 }, width: Math.max(6, Math.round((72 * done) / total)), round: 3, fill: "#accent" }),
        ),
    label(done === total ? "All done" : `${done} of ${total} tasks`, { size: 14, bold: true }),
  );

/** Small pigs in soft purple. It follows light and dark. */
export function* labLook(ui: SkinUi) {
  yield* ui.theme({
    base: "Paper",
    light: { text: "#40364f", muted: "#6e627e", accent: "#735b92", link: "#735b92", page: "#fbfafe", sidebar: "#ece7f5", popup: "#ffffff", line: "#e2dcea" },
    dark: { text: "#f4eff8", muted: "#c8bed6", accent: "#ceb9e9", link: "#ceb9e9", page: "#302b39", sidebar: "#272330", popup: "#393343", line: "#4e465b" },
    textFont: "Avenir Next",
    windowFont: "Avenir Next",
    headingFont: ROUND,
    textSize: 20,
    lineHeight: 1.7,
    lineWidth: 640,
    radius: 11,
  });
  yield* ui.noteText({
    align: "left",
    gap: 24,
    folds: "hover",
    title: { size: 48 },
    heading: { bold: false },
    heading2: { size: 29, space: 22 },
    quote: { italic: true, color: "#muted", border: "#accent", indent: 24 },
    done: { color: "#muted" },
    task: { open: art.open, done: art.done, size: 23, indent: 40, space: 12 },
    code: { fill: two("#f1edf8", "#272330"), round: 12, size: 15 },
  });
  yield* ui.plot({
    colors: [
      "#accent",
      two("#c9648d", "#f0a3bf"),
      two("#3f8f78", "#8fd0b8"),
      two("#b9832a", "#e8c170"),
      two("#4f74b9", "#9dbbee"),
      two("#a24fb3", "#dda3ea"),
      two("#b8573f", "#eda58f"),
      two("#6d6480", "#a99fba"),
    ],
    ramp: [two("#ece7f5", "#443a52"), two("#b99ad6", "#8f74b5"), two("#5b4478", "#e3d2f8")],
    flames: [
      two("#ffd4d9", "#8a5a6c"),
      two("#dfd4f1", "#64557c"),
      two("#f6dfb4", "#7f6a4a"),
      two("#cfe8dc", "#4a6d63"),
      two("#f3c3cf", "#7a4f63"),
      two("#cfd9f3", "#50608a"),
      two("#e8c9ea", "#6f5080"),
      two("#fbe0cc", "#846050"),
    ],
  });

  yield* ui.window((w) => {
    const more = w.agents.length - 3;
    const hasRoom = w.isWide && !w.hasPanel;
    const line = () => box({ grow: true, height: 1, fill: "#line" });
    return row(
      { fill: "#sidebar", align: "stretch" },
      w.hasSidebar &&
        col(
          { width: 308, pad: [18, 19, 16, 19] },
          box({ height: 56, pad: [0, 0, 29, 6], movesWindow: true }, row({ height: 27, spread: "between" }, dots(), listSwitch())),
          w.search(
            { height: 43, round: 12, pad: [0, 12], gap: 11, fill: RAISED, border: "#line", hover: { border: "#accent" } },
            icon("look", 30),
            label("Search notes", { grow: true, size: 16, color: "#muted" }),
          ),
          box({ height: 13 }),
          w.newNote({ height: 43, round: 12, fill: PILL, hover: { fill: PILL_HOVER } }, row({ grow: true, gap: 12, spread: "center" }, icon("plus", 22), round("New note", 17))),
          box({ height: 30 }),
          small("NOTES"),
          w.files({ grow: true, pad: [8, 0] }),
          w.agents.length > 0 &&
            col(
              { pad: [14, 0, 10, 0] },
              small("CONNECTED"),
              ...w.agents.slice(0, 3).map((agent) =>
                row(
                  { height: 60, gap: 14, pad: [0, 11], round: 12, press: { open: agent.path }, hover: { fill: HOVER } },
                  box({ width: 41, height: 41, fill: face(agent) }),
                  col({ grow: true }, round(agent.name, 17), label(`${agent.last === "edit" ? "Wrote in" : "Read"} ${agent.title}`, { size: 15, color: "#muted" })),
                ),
              ),
              more > 0 && label(`and ${more} more`, { size: 14, color: "#muted", pad: [0, 13] }),
            ),
          box({ height: 1, fill: "#line" }),
          box({ height: 12 }),
          w.openSettings({ height: 43, round: 12, pad: [0, 13], gap: 14, hover: { fill: HOVER } }, icon("settings", 22), label("Settings", { grow: true, size: 17, bold: true })),
        ),
      col(
        { grow: true },
        row(
          { height: 65, align: "end", gap: 16, pad: [0, 24, 0, w.hasSidebar ? 11 : 24] },
          !w.hasSidebar && box({ pad: [0, 0, 19, 0] }, row({ height: 27, gap: 12 }, dots(), listSwitch())),
          w.tabs({ grow: true, height: 65, align: "end" }),
        ),
        row(
          { grow: true, align: "stretch", fill: "#page" },
          box(
            { grow: true },
            ...lab(w.path, hasRoom),
            col(
              w.note({ grow: true, pad: [hasRoom ? 18 : 0, 0, 0, hasRoom ? 100 : 0] }),
              w.path !== "" &&
                row(
                  { height: 60, gap: 14, width: hasRoom ? 586 : undefined, pad: [0, hasRoom ? 0 : 214, 0, hasRoom ? 148 : 48] },
                  line(),
                  w.tasks.total > 0 && count(w.tasks),
                  icon("tail", 22),
                  line(),
                ),
            ),
          ),
          w.hasPanel && col({ width: w.isWide ? 330 : 270, pad: [20, 20, 20, 0] }, box({ grow: true, round: 16, pad: 14, fill: RAISED, border: "#line" }, w.panel)),
        ),
      ),
    );
  });

  yield* ui.note((note) =>
    box(
      note.body({ pad: [0, 40, 0, 16] }),
      box({ at: { top: 8, right: 8, bottom: 0 }, width: 7 }, note.scroll({ round: 4, color: PILL })),
    ),
  );

  yield* ui.file({ height: 46, size: 17 }, (file) =>
    row(
      { height: 43, gap: 15, round: 12, pad: [0, 12, 0, 13 + file.depth * 16], fill: file.isOpen ? OPEN : undefined, hover: file.isOpen ? {} : { fill: HOVER } },
      icon(file.isFolder ? "folder" : file.isSecret ? (file.isOpen ? "lockOpen" : "lock") : "file", 22),
      label(file.title, { grow: true, bold: file.isOpen }),
      file.isFolder && icon(file.isUnfolded ? "unfold" : "fold", 18),
      file.isOpen && icon("nap", 35),
    ),
  );
  yield* ui.tab((tab) =>
    box(
      { height: 65, pad: [16, 0, 0, 0] },
      tab.isOpen && icon("ears", 43, { at: { left: 85, top: 5 } }),
      row(
        { gap: 12, pad: [0, 13, 8, 21], round: [15, 15, 0, 0], color: tab.isOpen ? "#text" : "#muted", fill: tab.isOpen ? "#page" : undefined, hover: tab.isOpen ? {} : { color: "#text" } },
        icon("file", 22),
        label(tab.title, { size: 16, bold: tab.isOpen, italic: tab.isPreview }),
        box({ width: 10 }),
        tab.close({ size: 20, color: "#muted" }),
      ),
    ),
  );

  yield* ui.settings((s) =>
    row(
      { fill: "#sidebar", align: "stretch", round: s.isPanel ? 18 : 0, border: s.isPanel ? EDGE : undefined },
      col(
        { width: s.isNarrow ? 236 : 308, pad: [25, 19, 28, 19] },
        !s.isPanel && row({ height: 64, align: "start", pad: [0, 6], movesWindow: true }, dots()),
        round("Settings", 31, { height: 58, pad: [0, 13] }),
        s.search({ height: 40, size: 16, pad: [0, 12] }),
        s.pages({ grow: true, pad: [12, 0, 0, 0] }),
        s.back({ height: 43, round: 12, pad: [0, 13], hover: { fill: HOVER } }, row({ grow: true, gap: 14 }, icon("back", 22), label("Back to notes", { grow: true, size: 17, bold: true }))),
      ),
      box(
        { grow: true, fill: "#page", round: s.isPanel ? [0, 17, 17, 0] : 0 },
        s.isWide && box({ at: { right: 26, bottom: 14 }, width: 180, height: 140, fill: scene.thesis }),
        col(
          { pad: [s.isNarrow || s.isPanel ? 48 : 96, s.isWide ? 220 : s.isNarrow ? 30 : 56, 0, s.isWide ? 148 : s.isNarrow ? 30 : 56] },
          row({ spread: "between" }, round(s.title, s.isNarrow ? 32 : 46), s.scopes),
          s.page({ grow: true, pad: [22, 0, 0, 0] }),
        ),
      ),
    ),
  );
  yield* ui.settingsPage({ height: 48, size: 17 }, (page) =>
    row(
      { height: 43, pad: [0, 12, 0, 17], round: 12, fill: page.isOpen ? OPEN : undefined, hover: page.isOpen ? {} : { fill: HOVER } },
      label(page.title, { grow: true, bold: page.isOpen }),
      page.isOpen && icon("nap", 35),
    ),
  );
  yield* ui.setting({ height: 62, size: 17, border: "#line", sides: [0, 0, 1, 0] });
  yield* ui.settingTitle({ size: 19, font: ROUND, color: "#accent" });
  yield* ui.settingGroup({ sides: 0, round: 0 });
  yield* ui.controls({
    button: {
      height: 38,
      size: 16,
      round: 11,
      fill: "#sidebar",
      color: "#muted",
      hover: { fill: PILL, color: "#text" },
      pressed: { fill: PILL_HOVER },
      selected: { fill: OPEN, color: "#accent", border: EDGE, bold: true },
    },
    field: { fill: RAISED, border: EDGE, round: 11, height: 42, size: 16, color: "#text", focus: { border: "#accent" } },
    switch: { fill: two("#cbc0dc", "#5f556e"), color: two("#ffffff", "#302b39"), selected: { fill: "#accent" } },
    slider: { fill: PILL, color: "#accent", knob: { width: 24, height: 24, round: 12, fill: two("#ffffff", "#302b39"), border: "#accent" } },
  });

  yield* ui.popup((popup) => {
    const panel: BoxStyle = { fill: two("#fbfafe", "#302b39"), border: EDGE, round: 22, shadow: true, pad: 14 };
    if (popup.kind !== "search") return box(panel, popup.body);
    return box({ pad: [35, 22, 26, 22] }, icon("look", 44, { at: { top: 0, left: 50 } }), box(panel, popup.body));
  });
  yield* ui.result({ size: 17, round: 12, selected: { fill: two("#ece7f5", "#494057") }, hover: { fill: two("#f3f0f9", "#393343") } });
  yield* ui.menu({ fill: RAISED, color: "#text", border: "#line", round: 14, size: 15, selected: { fill: two("#ece7f5", "#4e465b"), round: 9 } });
  yield* ui.tip({ fill: two("#40364f", "#f4eff8"), color: two("#fbfafe", "#302b39"), round: 10, bold: true });
  yield* ui.button({ round: 10, hover: { fill: HOVER, color: "#text" }, pressed: { fill: PILL } });
}
