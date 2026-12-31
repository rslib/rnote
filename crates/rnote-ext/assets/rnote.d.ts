declare module "rnote" {
  import type { Context, Duration, Effect, SubscriptionRef } from "effect";
  import type { Command } from "rnote/skin";

  export type Handler<Args extends readonly unknown[], R> = (
    ...args: Args
  ) =>
    | R
    | Promise<R>
    | Generator<any, R, any>
    | Effect.Effect<R, unknown, RnoteEnv>;

  export type RnoteEnv =
    | VaultService
    | EditorService
    | HttpService
    | UiService
    | StorageService
    | WorkspaceService
    | CommandsService
    | Loaded;

  export interface HttpRequestOptions {
    method?: string;
    headers?: Record<string, string>;
    body?: string;
    timeoutMs?: number;
  }

  export interface HttpResponse {
    status: number;
    headers: Record<string, string>;
    body: string;
  }

  export interface VaultService {
    read(path: string): Effect.Effect<string, Error>;
    write(path: string, text: string): Effect.Effect<void, Error>;
    create(path: string, text: string): Effect.Effect<void, Error>;
    query(filter?: Record<string, unknown>): Effect.Effect<unknown[], Error>;
    /** The paths of all files, or of those in `folder`, from the root of the vault. A note ends in `.md`. */
    list(folder?: string): Effect.Effect<string[], Error>;
  }

  export interface EditorService {
    /** `path` starts at the root of the vault, such as `Sea/Harbor.md`. */
    open(path: string): Effect.Effect<void, Error>;
    insert(text: string): Effect.Effect<void, Error>;
    activeNote(): Effect.Effect<string | null, Error>;
  }

  export interface HttpService {
    request(
      url: string,
      opts?: HttpRequestOptions,
    ): Effect.Effect<HttpResponse, Error>;
    json<T = unknown>(
      url: string,
      opts?: HttpRequestOptions,
    ): Effect.Effect<T, Error>;
  }

  /** Why a command gave no text. Catch it with `Effect.catchTag("CommandError", ...)`. */
  export class CommandError extends Error {
    readonly _tag: "CommandError";
    /**
     * `NotAllowed` waits for your answer, `Failed` has a `code` and `NotText` is not UTF-8.
     * `TooMuch` means the output, arguments or saved setup results exceed the limit.
     */
    readonly reason: "NotAllowed" | "NotFound" | "Failed" | "TimedOut" | "TooMuch" | "NotText";
    /** What the program ended with, or null when it was stopped. */
    readonly code: number | null;
    /** The end of what it said about the error. */
    readonly stderr: string;
  }

  export interface CommandsService {
    run(program: string, ...args: string[]): Effect.Effect<string, CommandError>;
  }

  export interface UiService {
    notice(message: string): Effect.Effect<void, Error>;
  }

  export interface StorageService {
    get<T = unknown>(key: string): Effect.Effect<T | null, Error>;
    set(key: string, value: unknown): Effect.Effect<void, Error>;
    delete(key: string): Effect.Effect<void, Error>;
  }

  export interface WorkspacePaneState {
    id: number;
    tabs: string[];
    active: number;
    focused: boolean;
  }

  export interface WorkspaceState {
    panes: WorkspacePaneState[];
    sidebarOpen: boolean;
    rightPanelOpen: boolean;
  }

  export interface WorkspaceSplitOptions {
    split?: "right" | "down";
  }

  export interface WorkspaceService {
    state(): Effect.Effect<WorkspaceState, Error>;
    openTab(
      path: string,
      opts?: WorkspaceSplitOptions,
    ): Effect.Effect<void, Error>;
    closeTab(path?: string): Effect.Effect<void, Error>;
    split(direction: "right" | "down"): Effect.Effect<void, Error>;
    focusPane(
      direction: "left" | "right" | "up" | "down",
    ): Effect.Effect<void, Error>;
    toggleSidebar(open?: boolean): Effect.Effect<void, Error>;
    toggleRightPanel(open?: boolean): Effect.Effect<void, Error>;
    toggleBottomPanel(open?: boolean): Effect.Effect<void, Error>;
    openPane(
      id: string,
      opts?: WorkspaceSplitOptions,
    ): Effect.Effect<void, Error>;
  }

  /** Reads and writes notes. */
  export const Vault: Context.Service<VaultService, VaultService>;
  /** Opens notes and types in the open one. */
  export const Editor: Context.Service<EditorService, EditorService>;
  /** Gets data from the internet, when you allow it. */
  export const Http: Context.Service<HttpService, HttpService>;
  /** Runs programs. `cmd` uses it. */
  export const Commands: Context.Service<CommandsService, CommandsService>;
  /**
   * Runs a program and gives the text that it prints, such as `yield* cmd("git", "status")`.
   * There is no shell, and it ends after 10 seconds, or 2 in most functions that draw or fill in. While the config loads it runs in your home
   * folder and then in the vault. It does not work in a rule, a theme or a canvas block.
   */
  export function cmd(
    program: string,
    ...args: string[]
  ): Effect.Effect<string, CommandError, CommandsService>;
  /** Shows a notice. */
  export const Ui: Context.Service<UiService, UiService>;
  /** Keeps values of your scripts. */
  export const Storage: Context.Service<StorageService, StorageService>;
  /** Works with tabs, panes and panels. */
  export const Workspace: Context.Service<WorkspaceService, WorkspaceService>;

  /**
   * Colors by name, each as `#RRGGBB`. The ones that you leave out follow from `page`, `text` and
   * `accent`, except `error`, `agent`, the callouts and the colors of code.
   */
  export interface ThemeColors {
    /** The note and its tabs. */
    page?: string;
    /** The note list. The default is `page`. */
    sidebar?: string;
    /** Text, icons and buttons. */
    text?: string;
    /** The caret, switches and marks. */
    accent?: string;
    /** Dates, paths and hints. */
    muted?: string;
    /** Lines separating parts of the app. */
    line?: string;
    /** Menus, banners and code. */
    popup?: string;
    /** Errors and overdue tasks. */
    error?: string;
    /** Agents, their badges and changes. */
    agent?: string;
    /** Link underlines. */
    link?: string;
    /** Selected text. */
    selection?: string;
    /** Search matches, `==text==` in notes and the text you select in a PDF. */
    highlight?: string;
    /** Note callouts. */
    note?: string;
    /** Tip callouts. */
    tip?: string;
    /** Important callouts. */
    important?: string;
    /** Warning callouts. */
    warning?: string;
    /** Caution callouts. */
    caution?: string;
    /** Keywords in code. */
    keyword?: string;
    /** Strings in code. */
    string?: string;
    /** Comments in code. */
    comment?: string;
    /** Numbers in code. */
    number?: string;
    /** Types in code. */
    type?: string;
  }

  /** What `theme()` sets. A value that is wrong is left out, and a notice says why. */
  export interface ThemePatch {
    /** Light, dark or the same as the system. */
    mode?: "system" | "light" | "dark";
    /** The built-in theme to start with. */
    base?: "rnote" | "Paper" | "Forest" | "Ocean" | "High contrast";
    /** Colors for light mode. */
    light?: ThemeColors;
    /** Colors for dark mode. */
    dark?: ThemeColors;
    /** Font for notes. */
    textFont?: string;
    /** Font for titles and headings. */
    headingFont?: string;
    /** Font for code. */
    codeFont?: string;
    /** Font for the sidebar, tabs and menus. */
    windowFont?: string;
    /** Note text size in px. Headings and line width scale with it. From 14 to 22. The default is 17. */
    textSize?: number;
    /** Line height as a multiple of the text size. From 1.3 to 2. The default is 1.6. */
    lineHeight?: number;
    /** Title size in px. From 24 to 44. The default is 32. */
    titleSize?: number;
    /** Maximum line width in px at a text size of 17, or `full` to fill the pane. From 520 to 900. The default is 660. */
    lineWidth?: number | "full";
    /** Text size in px for the sidebar, tabs and menus. From 12 to 16. The default is 13. */
    uiSize?: number;
    /** Sidebar row height in px. It grows to fit the text if needed. From 24 to 36. The default is 28. */
    rowHeight?: number;
    /** Corner radius in px. From 0 to 12. The default is 6. */
    radius?: number;
    /** The lines between the items of a list: always soft, only under the mouse or none. */
    listLines?: "soft" | "hover" | "none";
  }

  /** The colors that rnote has now without the config. */
  export interface ThemeInput {
    mode: "light" | "dark";
    palette: Required<ThemeColors>;
  }

  export interface DailyNoteInput {
    date: string;
    year: number;
    month: number;
    day: number;
    weekday?: string;
    isWeekend: boolean;
  }

  export interface DailyNoteSpec {
    path: string;
    template?: string;
  }

  export interface BlockContext {
    notePath: string;
  }

  export type BlockOutput =
    | string
    | { kind: "text"; text: string }
    | { kind: "list"; items: string[] }
    | { kind: "kv"; items: Array<[string, string]> }
    | { kind: "kv"; entries: Record<string, string> }
    | {
        kind: "table";
        columns: string[];
        rows: string[][];
        links?: Array<string | null>;
      };

  export interface CommandContext {
    notePath: string;
  }

  export type PanelSide = "left" | "right" | "bottom";
  export type StatusAlign = "left" | "right";

  export interface PanelSpec {
    id: string;
    title: string;
    side: PanelSide;
  }

  export interface PointerEvent {
    kind: "down" | "up" | "move";
    x: number;
    y: number;
    button: number;
  }

  export interface PaneSpec {
    id: string;
    title: string;
    hasKey: boolean;
    hasPointer: boolean;
    tickMs: number | null;
  }

  export interface StatusSpec {
    id: string;
    align: StatusAlign;
  }

  export type CanvasShape =
    | {
        kind: "rect";
        x: number;
        y: number;
        w: number;
        h: number;
        fill?: string;
        stroke?: string;
        strokeWidth?: number;
      }
    | {
        kind: "line";
        x1: number;
        y1: number;
        x2: number;
        y2: number;
        stroke?: string;
        strokeWidth?: number;
      }
    | {
        kind: "circle";
        cx: number;
        cy: number;
        r: number;
        fill?: string;
        stroke?: string;
        strokeWidth?: number;
      }
    | {
        kind: "text";
        x: number;
        y: number;
        text: string;
        color?: string;
        size?: number;
      };

  export type UiNode =
    | string
    | {
        kind: "text";
        text: string;
        muted?: boolean;
        bold?: boolean;
        mono?: boolean;
      }
    | { kind: "badge"; text: string; tone?: string }
    | { kind: "divider" }
    | { kind: "button"; label: string; action: string; payload?: unknown }
    | {
        kind: "input";
        id: string;
        value?: string;
        placeholder?: string;
        submitAction: string;
      }
    | { kind: "link"; label: string; path: string }
    | { kind: "kv"; entries: Array<[string, string]> | Record<string, string> }
    | { kind: "list"; items: string[] }
    | {
        kind: "table";
        columns: string[];
        rows: string[][];
        links?: Array<string | null>;
      }
    | { kind: "row"; gap?: number; children?: UiNode[] }
    | { kind: "col"; gap?: number; children?: UiNode[] }
    | {
        kind: "canvas";
        width: number;
        height: number;
        shapes?: CanvasShape[];
        rgba?: Uint8Array | ArrayBuffer;
      };

  export interface PanelOptions {
    title: string;
    side?: PanelSide;
    render: Handler<[ctx: unknown], UiNode>;
    onAction?: Handler<[action: string, payload: unknown], void>;
  }

  export interface PaneOptions {
    title: string;
    render: Handler<[ctx: unknown], UiNode>;
    onAction?: Handler<[action: string, payload: unknown], void>;
    onKey?: Handler<[key: string], void>;
    onPointer?: Handler<[event: PointerEvent], void>;
    onTick?: Handler<[dtMs: number], void>;
    tickMs?: number;
  }

  export interface StatusOptions {
    align?: StatusAlign;
    render: Handler<[ctx: unknown], UiNode>;
    onAction?: Handler<[action: string, payload: unknown], void>;
  }

  /** What the parts of a config need. Only a config that loads has it. */
  export interface Loading {
    readonly rnote: "Loading";
  }
  /** What `get` of a slot needs. Only a handler has it. */
  export interface Loaded {
    readonly rnote: "Loaded";
  }
  /** Adds itself to the config with `yield*`. */
  export type Part = Effect.Effect<void, never, Loading>;
  /** What a config and an extension export. It can yield parts, services and other effects. */
  export type Setup = () => Generator<any, void, any>;

  /** The function that `config.ts` exports. An extension is a plain `function*`. */
  export function config(setup: Setup): Setup;

  export interface Slot<V, All = readonly V[]> {
    add(value: V): Part;
    /** All values as one, for a handler. It fails while the config still loads. */
    readonly get: Effect.Effect<All, never, Loaded>;
  }
  /**
   * A named place that configs and extensions add values to. `combine` makes one value of all
   * of them, and what it throws stops the load. The parts below are made with it.
   */
  export function slot<V>(name: string): Slot<V>;
  export function slot<V, All>(name: string, combine: (all: V[]) => All): Slot<V, All>;

  /** The colors, fonts and sizes of the app. The last value of a name wins. */
  export function theme(
    values: ThemePatch | Handler<[input: ThemeInput], ThemePatch | null | void>,
  ): Part;
  /**
   * All keys of each command, such as `{ "new-note": "cmd-j", bold: ["cmd-b", "f5"] }`. `[]` is for
   * no key. The letter comes last, after `cmd`, `ctrl`, `alt` and `shift`. On Linux `cmd` is Ctrl.
   * The name of your own command starts with `ext:`.
   */
  export function keys(keys: { readonly [name in Command]?: string | readonly string[] }): Part;
  /**
   * Gives words in the notes a look, such as `highlight("#later", { color: "#muted" })`. A text
   * is a whole word in the same case. A RegExp looks at one line at a time. Of two calls that fit
   * the same words, the later one wins for each name of the look.
   */
  export function highlight(what: string | RegExp, look: WordLook): Part;
  export interface WordLook {
    /** The words. The other colors are behind them and around them. */
    readonly color?: import("rnote/skin").Color;
    readonly fill?: import("rnote/skin").Color;
    readonly border?: import("rnote/skin").Color;
    /** The corners of the fill and the border, from 0 to 40 px. */
    readonly round?: number;
    readonly bold?: boolean;
    readonly italic?: boolean;
  }
  /** The daily note: its folder, name and template, or a function that gives its path. */
  export function daily(
    values:
      | { dir?: string; format?: string; template?: string }
      | Handler<[input: DailyNoteInput], DailyNoteSpec | null | void>,
  ): Part;
  /** The folder of the templates. */
  export function templates(dir: string): Part;
  /** The folder of the attachments, or a function that gives the one of a note. */
  export function attachments(
    dir: string | Handler<[notePath: string], string | null | void>,
  ): Part;
  /** Secret notes, which only a password opens. */
  export function encryption(options?: { lockAfter?: Duration.Input; password?: string | Effect.Effect<string, unknown, CommandsService> }): Part;
  /** Draws the code blocks with this name in a note. */
  export function block(
    name: string,
    run: Handler<[source: string, ctx: BlockContext], BlockOutput>,
  ): Part;
  /** Your own command in Cmd+K. */
  export function command(name: string, run: Handler<[ctx: CommandContext], void>): Part;
  /** Your own command after `/` in a note. The text that it gives goes in the note. */
  export function slash(name: string, run: Handler<[ctx: CommandContext], string | void>): Part;
  /** The value of `{{name}}` in a template. */
  export function variable(
    name: string,
    run: Handler<[ctx: CommandContext & { date: string }], string>,
  ): Part;
  /** Runs after a note is saved or a PDF gets a highlight. */
  export function on(
    event: "note.saved" | "pdf.highlighted",
    run: Handler<[payload: any], unknown>,
  ): Part;
  /**
   * Runs once when the config loads and then after each `time`, such as `"5 minutes"`. It runs
   * while a window of the vault is open or an agent works in it.
   */
  export function every(time: Duration.Input, run: Handler<[], void>): Part;

  /** A file as a rule sees it. Only a note has `props` and `tags`. */
  export interface Note {
    readonly path: string;
    readonly title: string;
    readonly type: "note" | "pdf" | "image" | "board" | "file";
    readonly props: Readonly<Record<string, any>>;
    readonly tags: readonly string[];
    /** Empty for a file that is not text. */
    readonly text: string;
  }
  interface ChangeBy {
    readonly agent: string;
    /** Why, in the words of the agent. */
    readonly reason: string | null;
  }
  /** What an agent wants to do. */
  export type Change = ChangeBy &
    (
      | { readonly action: "create"; readonly before: null; readonly after: Note }
      | { readonly action: "edit" | "rename"; readonly before: Note; readonly after: Note }
      | { readonly action: "delete"; readonly before: Note; readonly after: null }
    );
  /** What `ask` and `deny` need. Only a rule has it. */
  export interface Judging {
    readonly rnote: "Judging";
  }
  /** In a rule, `Vault` reads and does not write. */
  export type Rule<Arg> = (
    arg: Arg,
  ) =>
    | void
    | Promise<void>
    | Generator<any, void, any>
    | Effect.Effect<void, unknown, VaultService | HttpService | Loaded | Judging>;

  /** Agents cannot see, find or change these folders and files, such as `"Private/"`. */
  export function hide(...paths: string[]): Part;
  /** Agents may do this with no question to you where `query` matches, such as `"path:Inbox/"`. */
  export function allow(query: string, ...actions: ("rename" | "delete")[]): Part;
  /** Says what a note must be. It runs on each note that an agent leaves behind. */
  export function check(query: string, rule: Rule<Note>): Part;
  /** Says what may happen to the files that `query` matches, before or after the change. */
  export function guard(query: string, rule: Rule<Change>): Part;
  /** A note that was saved. `before` is null for a new note. */
  export interface Saved {
    readonly before: Note | null;
    readonly after: Note;
    /** The agent that saves, or null for you. */
    readonly agent: string | null;
    /** Today, such as `"2026-12-24"`. */
    readonly date: string;
  }
  type PropValue =
    | string
    | number
    | boolean
    | Date
    | null
    | undefined
    | readonly PropValue[]
    | { readonly [key: string]: PropValue };
  type Props = { readonly [key: string]: PropValue } | void;
  /** In a stamp, `Vault` reads and does not write. */
  export type Stamp = (
    saved: Saved,
  ) =>
    | Props
    | Promise<Props>
    | Generator<any, Props, any>
    | Effect.Effect<Props, unknown, VaultService | HttpService | Loaded>;
  /**
   * Sets properties in the front matter of a note after you or an agent save it, such as
   * `stamp("type:note", ({ date }) => ({ updated: date }))`. A `null` takes the property out.
   */
  export function stamp(query: string, run: Stamp): Part;

  /**
   * Ends the rule. The change waits for your answer. With `to`, the bot of that name may answer
   * too. It needs a key, which `rnote bots add <name>` makes.
   */
  export function ask(reason: string, options?: { to?: string }): Effect.Effect<never, never, Judging>;
  /** Ends the rule. The change is refused and the agent sees the reason. */
  export function deny(reason: string): Effect.Effect<never, never, Judging>;

  /** Your own panel at a side of the window. */
  export function panel(id: string, spec: PanelOptions): Part;
  /** Your own pane, which opens in a tab. */
  export function pane(id: string, spec: PaneOptions): Part;
  /** Your own text in the status bar. */
  export function status(id: string, spec: StatusOptions): Part;

  export function toEffect<Args extends readonly unknown[], R>(
    fn: Handler<Args, R>,
    ...args: Args
  ): Effect.Effect<R, unknown, RnoteEnv>;

  type PlotValue = string | number | Date | null;
  type PlotNumber = number | Date | null;
  /** The name of a column, or a function of the row. */
  export type Channel<R, V = PlotValue> =
    | { [K in keyof R]-?: R[K] extends V ? K : never }[keyof R]
    | ((row: R, index: number) => V);
  /**
   * A color such as `#1b6ca8`, a color of the theme (`#text`, `#muted`, `#line`, `#page`),
   * or a channel whose values get colors.
   */
  export type PlotPaint<R> = Channel<R> | `#${string}`;
  type Position<R, V = PlotValue> = Channel<R, V> | number;
  type RowHandler<R> = (
    row: R,
    index: number,
  ) => void | Generator<any, void, any> | Effect.Effect<void, unknown, any>;

  export type PlotColor = `#${string}`;
  /** A part of the plot in pixels, from the top left. */
  export interface PlotArea {
    x: number;
    y: number;
    width: number;
    height: number;
  }
  /** The middle and the radius. `from` and `to` are turns from the top, such as 0 and 0.25. */
  export interface PlotCircle {
    x: number;
    y: number;
    r: number;
    /** The radius of the hole. */
    inner?: number;
    from?: number;
    to?: number;
  }
  /** A line, or an area when it has a `fill`. */
  export interface PlotPoints {
    points: readonly { x: number; y: number }[];
  }
  export interface Gradient<From = unknown> {
    readonly from: From;
    readonly to: PlotColor;
    readonly angle: number;
  }
  /** Goes from one color to another. An `angle` of 180 goes down and one of 90 goes right. */
  export function gradient<const From extends string | ((row: any, index: number) => PlotValue)>(
    from: From,
    to: PlotColor,
    angle?: number,
  ): Gradient<From>;

  export interface ShapeLook {
    fill?: PlotColor | Gradient<PlotColor>;
    stroke?: PlotColor;
    /** The width of the stroke in pixels. */
    width?: number;
    /** From 0 to 1. */
    opacity?: number;
    /** The radius of the corners of a box in pixels. */
    round?: number;
  }
  export interface Shape {
    readonly look: ShapeLook;
  }
  /** A value for `draw` to yield. With no `fill` and no `stroke` it looks as the mark does. */
  export function shape(
    where: PlotArea | PlotCircle | PlotPoints,
    look?: ShapeLook,
  ): Shape;
  /**
   * Gives the shapes of a row in place of those of rnote. `where` is the place that rnote
   * gives to the row, with its `color`. `plot` is the part of the plot with the marks.
   */
  export type Draw<Where, Row> = (
    where: Where & { color: PlotColor },
    row: Row,
    plot: PlotArea,
  ) => Iterable<Shape>;

  export interface MarkLook<R, Where = PlotArea, Row = R> {
    draw?: Draw<Where, Row>;
    fill?: PlotPaint<R>;
    stroke?: PlotPaint<R>;
    /** From 0 to 1. */
    opacity?: number;
    text?: Channel<R>;
    /** What shows over the mark. Without it, the columns of the plot show. */
    tip?: Channel<R>;
    onClick?: RowHandler<R>;
  }

  export interface Mark {
    readonly kind: string;
    readonly rows: readonly unknown[];
    readonly options: object;
  }
  export type Marks = Mark | null | false | readonly Marks[];

  type Sides<R> = {
    x1: Position<R, PlotNumber>;
    x2: Position<R, PlotNumber>;
    y1: Position<R, PlotNumber>;
    y2: Position<R, PlotNumber>;
  };

  /** With `polar`, `draw` gets only the fields of a `PlotCircle`. */
  type BarLook<R> = Omit<MarkLook<R, PlotArea & Partial<PlotCircle>>, "fill"> & {
    fill?: PlotPaint<R> | Gradient<PlotPaint<R>>;
  };

  export function bar<R>(
    rows: readonly R[],
    options: BarLook<R> & {
      x: Position<R>;
      y: Position<R>;
      place?: "stack" | "group";
    },
  ): Mark;
  export function line<R>(
    rows: readonly R[],
    options: MarkLook<R, PlotPoints, readonly R[]> & {
      x: Position<R>;
      y: Position<R, PlotNumber>;
    },
  ): Mark;
  export function dot<R>(
    rows: readonly R[],
    options: Omit<MarkLook<R, PlotCircle>, "fill"> & {
      fill?: PlotPaint<R> | Gradient<PlotPaint<R>>;
      x: Position<R>;
      y: Position<R>;
      r?: Position<R, number>;
    },
  ): Mark;
  export function text<R>(
    rows: readonly R[],
    options: MarkLook<R> & {
      x: Position<R>;
      y: Position<R>;
      text: Channel<R>;
    },
  ): Mark;
  export function rule<R>(
    rows: readonly R[],
    options: MarkLook<R, PlotPoints> &
      (
        | {
            x: Position<R>;
            y1: Position<R, PlotNumber>;
            y2: Position<R, PlotNumber>;
          }
        | {
            y: Position<R>;
            x1: Position<R, PlotNumber>;
            x2: Position<R, PlotNumber>;
          }
      ),
  ): Mark;
  export function rect<
    R extends { x1: number; x2: number; y1: number; y2: number },
  >(rows: readonly R[], options?: BarLook<R> & Partial<Sides<R>>): Mark;
  export function rect<R>(
    rows: readonly R[],
    options: BarLook<R> & ({ x: Position<R>; y: Position<R> } | Sides<R>),
  ): Mark;

  /** A part of a tree. `x1` and `x2` go from 0 to 1, and `y1` is the depth. */
  export interface Box {
    id: string;
    name: string;
    depth: number;
    value: number;
    x1: number;
    x2: number;
    y1: number;
    y2: number;
  }
  /**
   * The boxes of a tree whose rows have a path such as `main;read`. `view` is the part of
   * the width to keep, and boxes too thin to see in it are left out.
   */
  export function partition<R>(
    rows: readonly R[],
    options: {
      path: Channel<R, string>;
      value: Channel<R, number>;
      view?: readonly [number, number];
    },
  ): readonly Box[];

  export interface PlotAxis {
    label?: string;
    domain?: readonly [PlotNumber, PlotNumber] | readonly string[];
    scale?: "linear" | "log" | "time" | "band";
    show?: boolean;
  }
  interface PlotFrame {
    color?: {
      domain?: readonly PlotValue[];
      range?: readonly string[];
      legend?: boolean;
    };
    width?: number;
    height?: number;
  }
  export type PlotSettings = {
    x?: PlotAxis;
    y?: PlotAxis;
    polar?: boolean;
  } & PlotFrame;

  const stateOf: unique symbol;
  type Frozen<S> = {
    [K in keyof S]: S[K] extends readonly unknown[] ? Readonly<S[K]> : S[K];
  };
  export type State<S> = { -readonly [K in keyof S]: Frozen<S>[K] } & {
    readonly [stateOf]: S;
  };
  /**
   * Values that the parts of a config share, or those of a canvas block. The panels or the plot
   * draw again when one gets a new value. `save` is the name to keep them under on the disk,
   * which only a config can do.
   */
  export const state: {
    <S extends object>(init: S, options?: { save?: string }): State<S>;
    ref<S>(state: State<S>): SubscriptionRef.SubscriptionRef<Readonly<Frozen<S>>>;
  };

  export type Drawn = Marks | ({ marks: Marks } & PlotSettings);
  /** A plot that brings its own state. */
  export type LivePlot<S = any> = {
    state: State<S> | SubscriptionRef.SubscriptionRef<S>;
    draw: (now: any) => Drawn;
  } & PlotSettings;

  type TreeOptions<R> = {
    path: Channel<R, string>;
    value: Channel<R, number>;
    /** The kind of a row. A box gets the color of the kind with the most in it. */
    fill?: Channel<R>;
  } & PlotSettings;
  /**
   * A flamegraph with the root on top, which fills its plot. rnote does the zoom, the search and
   * the full screen.
   */
  export function flamegraph<R>(
    rows: readonly R[],
    options: {
      path: Channel<R, string>;
      value: Channel<R, number>;
      /** The kind of a row. A box gets the color of the kind with the most in it. */
      fill?: Channel<R>;
      /** Columns to show for a box. Numbers add up, and a text shows its most common one. */
      tip?: (keyof R & string) | readonly (keyof R & string)[];
      /**
       * The rows of an older run to compare with. A box is then red when it has more now and blue
       * when it has less, so there is no `fill`.
       */
      before?: readonly R[];
    } & PlotFrame,
  ): Mark;
  /** Rings around the root. A click on a part zooms in, and one on the middle zooms out. */
  export function sunburst<R>(
    rows: readonly R[],
    options: TreeOptions<R>,
  ): LivePlot;

  /** The `canvas` that a canvas block has. */
  export interface Canvas {
    plot(marks: Marks | LivePlot, settings?: PlotSettings): void;
    plot<S>(
      state: State<S>,
      draw: (now: Readonly<Frozen<S>>) => Drawn,
      settings?: PlotSettings,
    ): void;
    plot<S>(
      ref: SubscriptionRef.SubscriptionRef<S>,
      draw: (now: S) => Drawn,
      settings?: PlotSettings,
    ): void;
  }
}

declare module "rnote/skin" {
  import type { Part, ThemeColors, ThemePatch } from "rnote";

  /** `#RRGGBB`, or a color of the theme, such as `#accent`, which follows light and dark. */
  export type Color = `#${keyof ThemeColors}` | (`#${string}` & {}) | ColorPair;
  /** A color for light mode and one for dark, each as `#RRGGBB`. */
  export interface ColorPair {
    readonly light: `#${string}`;
    readonly dark: `#${string}`;
  }

  /** Colors that run into each other. */
  export interface Fade {
    readonly fade: readonly FadeColor[];
    readonly to: "bottom" | "right";
  }
  /** A color, or a color and its place from 0 to 1. */
  export type FadeColor = Color | readonly [color: Color, at: number];
  /** 2 to 8 colors for `fill`, from the top to the bottom. More than 2 are for a box in a drawing. */
  export function fade(colors: readonly FadeColor[], options?: { to?: "bottom" | "right" }): Fade;

  export interface Look {
    fill?: Color | Fade;
    /** The color of the words and icons. */
    color?: Color;
    /** The color of the border. It is 1 px wide on each side while `sides` is not there. */
    border?: Color;
    /** The width of the border in px, from 0 to 8, or `[top, right, bottom, left]`. */
    sides?: number | readonly [top: number, right: number, bottom: number, left: number];
    /** How round the corners are, in px, from 0 to 40, or each one from the top left around. */
    round?: Corners;
    /** From 0 to 1. */
    opacity?: number;
    /** The name of a font on this device, or `System`. */
    font?: string;
    /** The size of the words in px, from 9 to 96. */
    size?: number;
    bold?: boolean;
    italic?: boolean;
  }
  export type Corners =
    | number
    | readonly [topLeft: number, topRight: number, bottomRight: number, bottomLeft: number];
  /** A look, and what changes in it while the part is in a state. */
  export interface ButtonStyle extends Look {
    /** The mouse is over it. */
    hover?: Look;
    /** The mouse button is down on it. */
    pressed?: Look;
  }
  export interface TabStyle extends ButtonStyle {
    /** The tab in front. */
    selected?: Look;
  }
  export interface MenuStyle extends Look {
    /** The row under the mouse or the one that the arrow keys mark. */
    selected?: Look;
  }
  export interface FileStyle extends TabStyle {
    /** The row that the arrow keys move. */
    focus?: Look;
    /** The height of a row in px, from 20 to 80. It is never lower than the words. */
    height?: number;
  }
  export interface LineStyle extends TabStyle {
    /** The height of a line in px, from 20 to 80. It is never lower than the words. */
    height?: number;
  }
  export interface SettingStyle extends Look {
    /** The mouse is over it. */
    hover?: Look;
    /** The least height of a row in px, from 20 to 80. */
    height?: number;
  }
  /** The box around a title of the settings and the rows under it. */
  export interface GroupStyle extends Omit<Look, "fill"> {
    fill?: Color;
    /** Where the title is: `above` the box, or on its `border`. */
    title?: "above" | "border";
  }
  /** What you can click and type in on the pages of the settings. */
  export interface ControlStyles {
    /** `selected` is the one that is on among buttons side by side, such as This vault. */
    button?: LineStyle;
    /** The boxes to type in or to choose from. */
    field?: Look & {
      /** The keyboard is in it. */
      focus?: Look;
      /** From 20 to 80 px. It is never lower than the words. */
      height?: number;
    };
    /** `color` is the knob or the check mark. */
    switch?: Look & {
      /** `check` makes it a box of `size` px with a check mark. */
      mark?: "knob" | "check";
      /** The switch is on. */
      selected?: Look;
    };
    /** `fill` is the line, and `color` its part up to the knob. */
    slider?: Look & {
      /** `width` and `height` are from 4 to 40 px. */
      knob?: Look & { width?: number; height?: number };
    };
  }

  export interface PlotStyle {
    /** 2 to 8 colors, one for each name in the order of the plot. */
    colors?: readonly Color[];
    /** The colors for numbers, from low to high. */
    ramp?: readonly [low: Color, middle: Color, high: Color];
    /** 2 to 8 colors for the boxes of a flamegraph. The default is `colors`. */
    flames?: readonly Color[];
  }

  /** The looks of the words of a note. */
  export interface NoteText {
    /** The height of an empty line in px, from 8 to 100. */
    gap?: number;
    /** When the arrows that fold a heading show. */
    folds?: "always" | "hover";
    /** The first heading, when it is the name of the note. */
    title?: Omit<Heading, "space">;
    /** All headings. `heading2` changes level 2, and `heading3` level 3 and lower. */
    heading?: Heading;
    heading2?: Heading;
    heading3?: Heading;
    /** `border` colors the bar at the left. With `fill` or `sides` the quote is in a box. */
    quote?: Pick<Look, "color" | "font" | "bold" | "italic" | "border" | "sides" | "round"> & {
      fill?: Color;
      /** From the bar or the side of the box to the words, in px. */
      indent?: number;
    };
    /** The words of a task that is done. */
    done?: Pick<Look, "color">;
    /**
     * The box of a task. `color` is its mark, and `size` its side. `open` and `done` are pictures
     * in place of the box of a task to do, and of a done one.
     */
    task?: Pick<Look, "color" | "border" | "size"> & {
      fill?: Color;
      round?: number;
      mark?: "check" | "brush";
      open?: Picture;
      done?: Picture;
      /** From the left of the box to the words, in px. */
      indent?: number;
      /** The room above a task in px. */
      space?: number;
    };
    /** The box behind a code block, and the size of its words. */
    code?: Pick<Look, "border" | "size"> & {
      fill?: Color;
      round?: number;
      /** From the side of the box to the words, in px. */
      indent?: number;
    };
  }
  /** `size` goes up to 96, `border` colors a line under it, and `space` is the room above in px. */
  export type Heading = Pick<Look, "color" | "font" | "size" | "bold" | "italic" | "border"> & {
    space?: number;
  };

  /** A picture from the folder of the skin. */
  export interface Picture {
    readonly image: string;
    readonly fit: Fit;
  }
  /**
   * `cover` fills the box, `contain` shows all of it, `tile` repeats it at its own size. `stretch`
   * makes it as big as the box, with the same round corners.
   */
  export type Fit = "cover" | "contain" | "stretch" | "tile";
  /** `path` starts at the folder of the file that calls. With two of them it follows light and dark. */
  export function image(path: string | { light: string; dark: string }, options?: { fit?: Fit }): Picture;

  /** How a box looks and where it goes. Every size is in px. */
  export interface BoxStyle extends Omit<Look, "fill"> {
    fill?: Color | Fade | Picture;
    /** A soft shadow under the box. */
    shadow?: boolean;
    width?: number;
    height?: number;
    /** Takes the room that the others leave. */
    grow?: boolean;
    /** The room inside: all sides, `[up and down, sides]` or `[top, right, bottom, left]`. */
    pad?: number | readonly [number, number] | readonly [number, number, number, number];
    /** The room between the things in it. */
    gap?: number;
    /** Across the box. A row starts with `center`, and a column with `stretch`. */
    align?: "start" | "center" | "end" | "stretch";
    /** Along the box. */
    spread?: "start" | "center" | "end" | "between";
    /** Puts it at these distances from the edges of the box around it, over the others. */
    at?: { top?: number; right?: number; bottom?: number; left?: number };
    /** What changes while the mouse is over the whole file row or tab, or over the box with `press`. */
    hover?: Look;
    /**
     * What a click does: a command, `toggle()` or `{ open: path }`. The note keeps the keyboard.
     * Only `ui.window`, `ui.note` and `ui.settings` have clicks.
     */
    press?: Command | Toggle | OpenFile;
    /** With `press`: the mouse button is down on it. */
    pressed?: Look;
    /** With `press`: its command cannot run now, such as `go-back` with nothing before. */
    disabled?: Look;
    /** The mouse moves the window by this box. Not with `press`. */
    movesWindow?: boolean;
  }
  /** A command of rnote, or `ext:` and the name of one of yours. */
  export type Command =
    | "actual-text-size"
    | "bigger-text"
    | "bold"
    | "bring-back-note"
    | "change-main-password"
    | "check-for-updates"
    | "close-tab"
    | "close-vault"
    | "close-window"
    | "code"
    | "copy-paper-pdf"
    | "encrypt-note"
    | "find-in-note"
    | "first-tab"
    | "focus-down"
    | "focus-left"
    | "focus-note"
    | "focus-right"
    | "focus-right-panel"
    | "focus-sidebar"
    | "focus-up"
    | "full-screen"
    | "go-back"
    | "go-forward"
    | "highlight"
    | "import-board"
    | "insert-template"
    | "italic"
    | "keyboard-shortcuts"
    | "last-tab"
    | "link"
    | "lock-secret-notes"
    | "make-secret"
    | "minimize-window"
    | "move-item-down"
    | "move-item-up"
    | "move-note"
    | "move-tab-to-window"
    | "move-to-own-note"
    | "new-board"
    | "new-note"
    | "new-secret-note"
    | "new-window"
    | "next-tab"
    | "open-config"
    | "open-daily-note"
    | "open-finder"
    | "open-graph"
    | "open-help"
    | "open-history"
    | "open-pages"
    | "open-search"
    | "open-tasks"
    | "open-vault"
    | "paste-plain"
    | "previous-tab"
    | "refresh-paper-notes"
    | "reload-extensions"
    | "rename-note"
    | "report-problem"
    | "show-in-files"
    | "smaller-text"
    | "split-down"
    | "split-right"
    | "strikethrough"
    | "task"
    | "toggle-bottom-panel"
    | "toggle-right-panel"
    | "toggle-settings"
    | "toggle-sidebar"
    | "toggle-skin"
    | "toggle-source-mode"
    | "toggle-vault-bar"
    | "trash-note"
    | "whats-new"
    | "zoom-in-item"
    | "zoom-out-item"
    | "zoom-window"
    | `ext:${string}`;
  /** A switch of the window. A click on a box with it in `press` turns it. */
  export interface Toggle {
    readonly toggle: string;
    readonly isOn: boolean;
  }
  /** Opens a file of the vault, such as `Sea/Crew.md`. The box is `disabled` when there is none. */
  export interface OpenFile {
    readonly open: string;
  }
  /** Parts whose boxes take clicks. */
  interface TakesClicks {
    /** The switch `name`, on at first. All drawings of a window share it. */
    toggle(name: string, options?: { on?: boolean }): Toggle;
  }
  export interface LabelStyle extends BoxStyle {
    /** The room between the letters, from 0 to 20. */
    spacing?: number;
  }

  /** Something on the screen. */
  export interface Drawing {
    readonly kind: string;
  }
  /** A part that rnote draws and that works by itself. Its style is the box around it. */
  export interface Piece {
    (style?: BoxStyle): Drawing;
  }
  /** A button that can hold things of your own in place of its icon or word. */
  export interface ButtonPiece {
    (style: BoxStyle, ...children: Child[]): Drawing;
    (...children: Child[]): Drawing;
  }
  /** `false`, `null` and `undefined` draw nothing, so `isOpen && dot` works. */
  export type Child = Drawing | Piece | ButtonPiece | string | number | boolean | null | undefined | readonly Child[];
  interface BoxOf {
    (style: BoxStyle, ...children: Child[]): Drawing;
    (...children: Child[]): Drawing;
  }
  /** Holds things side by side. */
  export const row: BoxOf;
  /** Holds things one below the other. */
  export const col: BoxOf;
  /** Holds things on top of each other. */
  export const box: BoxOf;
  /** Words on one line, at most 2,000 letters. */
  export function label(text: string | number, style?: LabelStyle): Drawing;
  /** The time of now, such as 14:05. */
  export function clock(style?: LabelStyle): Drawing;

  /** Gives one box for the part. `before()` is what the part looked like without this function. */
  export type Draw<T> = (it: Readonly<T>, before: () => Drawing) => Drawing;

  export interface FileRow {
    title: string;
    path: string;
    /** Its place in the list, from 0. */
    index: number;
    /** How many folders it is in. */
    depth: number;
    isOpen: boolean;
    /** The arrow keys are on it. */
    isFocused: boolean;
    /** A note and the folder of its name are one row, which is not a folder. */
    isFolder: boolean;
    /** The notes in the folder show. */
    isUnfolded: boolean;
    /** The number of notes in the folder or in the folder of the note. */
    count: number;
    isSecret: boolean;
  }
  export interface Tab {
    title: string;
    path: string;
    /** Its place in the row, from 0. */
    index: number;
    isOpen: boolean;
    /** Another note takes its place, because nobody kept it. */
    isPreview: boolean;
    isSecret: boolean;
    close: Piece;
  }
  export interface NotePage extends TakesClicks {
    title: string;
    path: string;
    /** Its place among the notes that the file list shows, from 0. */
    index: number;
    /** How many notes the file list shows. */
    count: number;
    isSecret: boolean;
    /** The text of the note. The page must have it. */
    body: Piece;
    /** The part of the scroll bar that moves, as wide as its box, in its `color`. */
    scroll: Piece;
  }
  /** The note beside a drawing of `margin`. */
  export interface MarginNote extends TakesClicks {
    title: string;
    path: string;
    /** Its place among the notes that the file list shows, from 0. */
    index: number;
    /** How many notes the file list shows. */
    count: number;
    isSecret: boolean;
    /** The checkboxes in the note. A secret note has none here. */
    tasks: { done: number; total: number };
  }
  /** An agent that is connected and that used a file of this vault. */
  export interface Agent {
    name: string;
    /** What it did last. rnote does not know what it does now. */
    last: "read" | "edit";
    /** The name of the file, and its path in the vault. */
    title: string;
    path: string;
  }
  export interface AppWindow extends TakesClicks {
    /** The name of the vault. */
    vault: string;
    /** The name of the open tab, or an empty text. */
    title: string;
    /** Its path in the vault, or an empty text. */
    path: string;
    /** `false` when the window is narrow or the sidebar is hidden. */
    hasSidebar: boolean;
    /** The panel at the right is open. */
    hasPanel: boolean;
    /** The window is less than 900 px wide. */
    isNarrow: boolean;
    /** The window is at least 1200 px wide, so a column at each side leaves room for the note. */
    isWide: boolean;
    /** The agents by name, at most 8. */
    agents: readonly Agent[];
    /** The checkboxes of the open note. A secret note has 0. */
    tasks: { readonly done: number; readonly total: number };
    search: ButtonPiece;
    newNote: ButtonPiece;
    openSettings: ButtonPiece;
    /** The words that change the list: Files, Recent, Tasks and Search. */
    lists: Piece;
    /** The list of the files. Without it and without a switch rnote puts its own sidebar at the left. */
    files: Piece;
    /** The tabs, with `gap` between them. Without it they stay above the note. */
    tabs: Piece;
    /** The open note, or the split. The window must have it. */
    note: Piece;
    /** What the scripts show with `status()`. Without it rnote has its own line at the bottom. */
    status: Piece;
    /** The panel at the right. Without it rnote puts it there itself. */
    panel: Piece;
  }

  export interface AppSettings extends TakesClicks {
    /** The name of the vault. */
    vault: string;
    /** The page that shows, such as `Appearance`. */
    title: string;
    /** `true` when there is little room beside the list of the pages. */
    isNarrow: boolean;
    /** The settings are at least 1200 px wide. */
    isWide: boolean;
    /** The settings lie over the note, so they need no window buttons. In a small window they fill it. */
    isPanel: boolean;
    /** The list of the pages, or tabs with `flow: "row"`. `ui.settingsPage` draws each one. */
    pages: (style?: BoxStyle & { flow?: "row" | "col" }) => Drawing;
    /** The rows of the page. The settings must have it. */
    page: Piece;
    search: Piece;
    /** This vault or all vaults, on the pages that have both. */
    scopes: Piece;
    /** Goes back to the notes, as Escape does. */
    back: ButtonPiece;
  }
  export interface SettingsPage {
    title: string;
    /** Its place in the list, from 0. */
    index: number;
    isOpen: boolean;
  }
  export interface Popup {
    kind: "search" | "message";
    /** What is in it. The popup must have it. */
    body: Piece;
    /** Closes it, as Escape does. */
    close: ButtonPiece;
  }

  /** What `setup` changes. A later line wins, name by name. */
  export interface SkinUi {
    /** The same values as `theme()`. */
    theme(values: ThemePatch): Part;
    /** The rows of the files and folders. */
    file(style: FileStyle, draw?: Draw<FileRow>): Part;
    file(draw: Draw<FileRow>): Part;
    /** The tabs above the note. */
    tab(style: TabStyle, draw?: Draw<Tab>): Part;
    tab(draw: Draw<Tab>): Part;
    /** The icon buttons of the window. Buttons that ask for a password or an answer stay. */
    button(style: ButtonStyle): Part;
    /** The words, headings, quotes and tasks of a note. */
    noteText(style: NoteText): Part;
    /** What is around the text of the open note. A split has no such box. */
    note(draw: Draw<NotePage>): Part;
    /**
     * A drawing beside the words of each open note, `width` px wide and as high as the pane. It stays
     * while the note scrolls. It shows only when it fits, 32 px from the words.
     */
    margin(side: "left" | "right", style: { width: number }, draw: Draw<MarginNote>): Part;
    /** Where everything goes in the window, and what is behind it. */
    window(draw: Draw<AppWindow>): Part;
    /** Where everything goes in the settings. rnote draws them itself while they ask something. */
    settings(draw: Draw<AppSettings>): Part;
    /** The lines in the list of the settings. */
    settingsPage(style: LineStyle, draw?: Draw<SettingsPage>): Part;
    settingsPage(draw: Draw<SettingsPage>): Part;
    /** The rows on a page of the settings. */
    setting(style: SettingStyle): Part;
    /** The titles over the groups of rows in the settings. */
    settingTitle(style: Look): Part;
    /** The box around each title of the settings and its rows. */
    settingGroup(style: GroupStyle): Part;
    /** The buttons, boxes, switches and sliders of the settings. Those of a question stay. */
    controls(styles: ControlStyles): Part;
    /** What is behind the search and the messages. A question has its own look. */
    popup(draw: Draw<Popup>): Part;
    /** The lines in the search. */
    result(style: TabStyle): Part;
    /** The menu of a right click and each open list. `selected` is the marked row. */
    menu(style: MenuStyle): Part;
    /** The hint that shows while the mouse rests on a thing. */
    tip(style: Look): Part;
    /** The colors of the plots and flamegraphs on the screen. A PDF keeps those of rnote. */
    plot(style: PlotStyle): Part;
  }

  /** The values that an option can have, the first one as the default, or on and off. */
  export type SkinOption = boolean | readonly [string, ...string[]];
  export type SkinOptions = Record<string, SkinOption>;
  export type SkinValues<O extends SkinOptions> = {
    readonly [K in keyof O]: O[K] extends readonly string[] ? O[K][number] : boolean;
  };

  /** Makes a skin in a file of its own. Add it with `yield*`, in a config or in another skin. */
  export function skin<const O extends SkinOptions = {}>(
    name: string,
    parts: {
      options?: O;
      setup(ui: SkinUi, options: SkinValues<O>): Generator<any, void, any>;
    },
  ): (options?: Partial<SkinValues<O>>) => Part;
}

declare module "rnote/skins" {
  import type { Part } from "rnote";

  /** Quiet paper with thin letters. `coast` draws hills under the files and a boat beside the note. */
  export function scroll(options?: { coast?: boolean }): Part;
  /** The blue windows of 2001. `desktop` puts the meadow around them. */
  export function xp(options?: { desktop?: boolean }): Part;
  /** The quest log of a game. `party` shows the agents that are here. */
  export function game(options?: { party?: boolean }): Part;
  /**
   * A pink pig that watches your tasks. `moon` is the dark one, who sleeps. `lab` has small pigs at
   * work, and it follows light and dark.
   */
  export function piggy(options?: { look?: "pals" | "moon" | "lab" }): Part;
  /** The look of rnote, for a vault when all vaults have a skin. */
  export function plain(): Part;
}
