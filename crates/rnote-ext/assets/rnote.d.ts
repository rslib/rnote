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
