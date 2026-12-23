declare module "rnote" {
  import type { Context, Effect } from "effect";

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
    | WorkspaceService;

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
    list(folder?: string): Effect.Effect<string[], Error>;
  }

  export interface EditorService {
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

  export const Vault: Context.Tag<VaultService, VaultService>;
  export const Editor: Context.Tag<EditorService, EditorService>;
  export const Http: Context.Tag<HttpService, HttpService>;
  export const Ui: Context.Tag<UiService, UiService>;
  export const Storage: Context.Tag<StorageService, StorageService>;
  export const Workspace: Context.Tag<WorkspaceService, WorkspaceService>;

  export interface ThemeInput {
    mode: "light" | "dark" | string;
    palette: Record<string, unknown>;
  }

  export type ThemePatch = Record<string, unknown>;

  export interface KeyBindingSpec {
    key: string;
    command: string;
    when?: string;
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

  export type RuleDecision = "allow" | "ask" | "deny";

  export interface RuleInput {
    action: string;
    path: string;
    agent?: string;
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

  export interface RnoteApp {
    theme(handler: Handler<[input: ThemeInput], ThemePatch | null | void>): void;
    keymap(handler: Handler<[], KeyBindingSpec[]>): void;
    dailyNote(
      handler: Handler<[input: DailyNoteInput], DailyNoteSpec | null | void>,
    ): void;
    attachmentsDir(
      handler: Handler<[notePath: string], string | null | void>,
    ): void;
    rule(handler: Handler<[input: RuleInput], RuleDecision | null | void>): void;
    block(
      name: string,
      handler: Handler<[source: string, ctx: BlockContext], BlockOutput>,
    ): void;
    command(
      name: string,
      handler: Handler<[ctx: CommandContext], void>,
    ): void;
    slash(name: string, handler: Handler<[ctx: CommandContext], string | void>): void;
    var(name: string, handler: Handler<[ctx: CommandContext], string>): void;
    on(
      event: string,
      handler: Handler<[payload: unknown], unknown>,
    ): void;
    panel(id: string, spec: PanelOptions): void;
    pane(id: string, spec: PaneOptions): void;
    status(id: string, spec: StatusOptions): void;
  }

  export interface PluginDescriptor {
    id: string;
    setup: (app: RnoteApp) => void;
  }

  export function defineConfig(setup: (app: RnoteApp) => void): PluginDescriptor;
  export function defineExtension(spec: PluginDescriptor): PluginDescriptor;
  export function toEffect<Args extends readonly unknown[], R>(
    fn: Handler<Args, R>,
    ...args: Args
  ): Effect.Effect<R, unknown, RnoteEnv>;
}
