mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rnote_client::script::settings::SETTINGS;
use rnote_ext::{
    CanvasShape, CustomBlockOutput, DailyNoteSpec, ExtError, ExtHost, ExtRuntime, HostFuture,
    HttpRequest, HttpResponse, ModuleFiles, ModuleSource, NoopHost, PaneSpec, PanelSide, PanelSpec,
    PointerEvent, RNOTE_DTS, SkinAsk, StatusAlign, StatusSpec, SurfaceKind, UiNode, VaultConfig,
    WorkspaceAction, config_edit, strip_typescript_module,
    theme::{
        BASES, Color, ColorName, Kind, LIST_LINES, STYLE_NAMES, Setting, SizeName, SkinNode,
        SkinNodeKind, SkinPart, TABLE, ThemeCall, ThemeValues, WordRules,
    },
};
use serde_json::{Value, json};

use common::MockHost;

#[test]
fn strip_ts_module_preserves_imports_exports_and_generators() {
    let src = r#"
import type { Foo } from "rnote";
import { Effect, type Schedule } from "effect";
import { block, config, Http } from "rnote";

export interface Paper { title: string; year: number; }
export type Tag = string | number;

export function formatTitle<T extends string>(t: T): string {
  return `${t as string}!`;
}

export async function* gen(x: number): AsyncGenerator<number> {
  // comment with : type and as string
  yield x + 1;
}

export default config(function* () {
  yield* block("arxiv", function* (source: string) {
    const http = yield* Http;
    const raw: string = source.trim();
    return { kind: "text", text: `${raw}` };
  });
});
"#;
    let js = strip_typescript_module(src);
    assert!(js.contains("import { Effect"), "got:\n{js}");
    assert!(!js.contains("type Schedule"), "got:\n{js}");
    assert!(!js.contains("import type"), "got:\n{js}");
    assert!(!js.contains("export interface"), "got:\n{js}");
    assert!(!js.contains("export type Tag"), "got:\n{js}");
    assert!(js.contains("export function formatTitle("), "got:\n{js}");
    assert!(js.contains("export async function* gen("), "got:\n{js}");
    assert!(js.contains("export default config("), "got:\n{js}");
    assert!(js.contains("function* (source)"), "got:\n{js}");
    assert!(
        js.contains("comment with : type and as string"),
        "got:\n{js}"
    );
}

#[tokio::test]
async fn loads_effect_and_rnote_sdk_and_exports_dts() {
    assert!(RNOTE_DTS.contains("declare module \"rnote\""));
    assert!(RNOTE_DTS.contains("export type Handler"));
    let host = Arc::new(MockHost::default());
    host.notes
        .lock()
        .unwrap()
        .insert("hello.md".into(), "world".into());
    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let cfg = r#"
import { Effect, Schedule } from "effect";
import { block, config, Http, Ui, Vault } from "rnote";

export default config(function* () {
  yield* block("greet", function* () {
    const vault = yield* Vault;
    const ui = yield* Ui;
    const text = yield* vault.read("hello.md");
    yield* ui.notice(`read ${text}`);
    console.log("greet ran", text);
    return `hello ${text}`;
  });
});
"#;
    let manifest = rt.reload_from_source(cfg, None).await.unwrap();
    assert_eq!(manifest.blocks, vec!["greet"]);
    let out = rt
        .eval_block("greet", "", "index.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(out, CustomBlockOutput::Text("hello world".into()));
    assert_eq!(*host.notices.lock().unwrap(), vec!["read world"]);
    assert!(rt.logs().iter().any(|l| l.message.contains("greet ran")));
}

#[tokio::test]
async fn generator_block_retries_http_with_schedule() {
    let host = Arc::new(MockHost {
        fail_http_before: 2,
        http_body: r#"{"title":"Attention Is All You Need","year":2017}"#.into(),
        ..Default::default()
    });
    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let cfg = r#"
import { Effect, Schedule } from "effect";
import { block, config, Http } from "rnote";

export default config(function* () {
  yield* block("arxiv", function* (source: string) {
    const http = yield* Http;
    const id: string = source.trim();
    const data = yield* http
      .json(`https://example.test/arxiv/${id}`)
      .pipe(Effect.retry(Schedule.recurs(2)));
    return {
      kind: "kv",
      items: [
        ["id", id],
        ["title", data.title],
        ["year", String(data.year)],
      ],
    };
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    let out = rt
        .eval_block("arxiv", "1706.03762\n", "papers.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(host.http_calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        out,
        CustomBlockOutput::Kv(vec![
            ("id".into(), "1706.03762".into()),
            ("title".into(), "Attention Is All You Need".into()),
            ("year".into(), "2017".into()),
        ])
    );
}

#[tokio::test]
async fn effect_sleep_and_timeout_cancellation() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { Effect } from "effect";
import { block, config } from "rnote";

export default config(function* () {
  yield* block("sleep_ok", function* () {
    const start = performance.now();
    yield* Effect.sleep("20 millis");
    const elapsed = Math.round(performance.now() - start);
    return `slept:${elapsed >= 15}`;
  });
  yield* block("sleep_timeout", function* () {
    yield* Effect.sleep("5 seconds").pipe(Effect.timeout("40 millis"));
    return "unreachable";
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    let ok = rt
        .eval_block("sleep_ok", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(ok, CustomBlockOutput::Text("slept:true".into()));

    let start = Instant::now();
    let err = rt
        .eval_block("sleep_timeout", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap_err();
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "timeout took too long: {elapsed:?}"
    );
    assert!(
        matches!(&err, ExtError::Timeout(text) if text.contains("timed out after '40ms'")),
        "expected timeout error, got: {err:?}"
    );
}

#[tokio::test]
async fn a_loop_that_yields_lets_the_timers_run() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { Effect } from "effect";
import { block, config } from "rnote";

export default config(function* () {
  yield* block("spin", () => Effect.forever(Effect.yieldNow).pipe(Effect.timeout("40 millis")));
  yield* block("many", function* () {
    for (let i = 0; i < 20000; i++) yield* Effect.yieldNow;
    return "done";
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    let start = Instant::now();
    let err = rt
        .eval_block("spin", "", "a.md", Duration::from_secs(10))
        .await
        .unwrap_err();
    // The timer of the script fires while the loop runs, long before the limit of the call.
    assert!(
        matches!(&err, ExtError::Timeout(text) if text.contains("timed out after '40ms'")),
        "got: {err:?}"
    );
    assert!(start.elapsed() < Duration::from_secs(5));
    // With a timer of 1 ms for each yield this takes more than 20 s.
    let done = rt
        .eval_block("many", "", "a.md", Duration::from_secs(18))
        .await
        .unwrap();
    assert_eq!(done, CustomBlockOutput::Text("done".into()));
}

fn theme_call(line: u32, values: serde_json::Value) -> ThemeCall {
    ThemeCall {
        at: format!("__entry__.ts:{line}"),
        global: false,
        values,
        problem: None,
        skin: None,
        part: None,
        draw: None,
    }
}

#[tokio::test]
async fn highlight_gives_its_rules_in_order() {
    let config = r##"import { config, highlight } from "rnote";
export default config(function* () {
  yield* highlight("#TODO", { color: "#warning" });
  yield* highlight(/\bfix/gi, { fill: { light: "#ffee00", dark: "#554400" }, round: 3 });
  yield* highlight(7 as never, undefined as never);
});"##;
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let loaded = rt.reload_from_source(config, None).await.unwrap();
    let calls = serde_json::to_value(&loaded.highlights).unwrap();
    assert_eq!(
        calls,
        json!([
            { "text": "#TODO", "look": { "color": "#warning" }, "at": "__entry__.ts:3" },
            {
                "pattern": "\\bfix",
                "flags": "gi",
                "look": { "fill": { "light": "#ffee00", "dark": "#554400" }, "round": 3 },
                "at": "__entry__.ts:4"
            },
            { "look": null, "at": "__entry__.ts:5" },
        ])
    );
    let (rules, problems) = WordRules::read(&loaded.highlights);
    assert_eq!(rules.looks().count(), 2);
    assert_eq!(
        problems,
        ["__entry__.ts:5: highlight needs a text or a RegExp first"]
    );
}

#[tokio::test]
async fn all_app_hooks_execute_and_return_typed_values() {
    let host = Arc::new(MockHost::default());
    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let cfg = r##"
import { attachments, command, config, daily, keys, on, slash, templates, theme, Ui, variable } from "rnote";

export default config(function* () {
  yield* keys({ "new-note": "cmd-j", "ext:hello": ["cmd-alt-y", "f5"], bold: "cmd-1" });
  yield* keys({ "new-note": ["cmd-n"], bold: [] });
  yield* theme({ dark: { page: "#101010" } });
  yield* theme((input) => ({ [input.mode]: { accent: input.palette.page } }));
  yield* theme(() => {});
  yield* daily({ dir: "./journal/", format: "YYYY" });
  yield* daily({ format: "YYYY-MM" });
  yield* templates("tpl");
  yield* daily((d) => ({
    path: `daily/${d.year}-${String(d.month).padStart(2, "0")}-${String(d.day).padStart(2, "0")}.md`,
    template: "templates/daily.md",
  }));
  yield* attachments((notePath) => `assets/${notePath.replace(/\.md$/, "")}`);
  yield* command("hello", function* (ctx) {
    const ui = yield* Ui;
    yield* ui.notice(`hi from ${ctx.notePath}`);
  });
  yield* slash("sig", () => "signature");
  yield* variable("greeting", () => "howdy");
  yield* on("note.before_save", (payload: { text: string }) => ({
    text: payload.text.trimEnd(),
  }));
});
"##;
    let m = rt.reload_from_source(cfg, None).await.unwrap();
    assert!(m.has_theme);
    assert!(m.has_daily_note);
    assert!(m.has_attachments_dir);
    assert_eq!(m.commands, vec!["hello"]);
    assert_eq!(m.slashes, vec!["sig"]);
    assert_eq!(m.vars, vec!["greeting"]);
    assert_eq!(m.hooks, vec!["note.before_save"]);

    let theme = rt
        .eval_theme("dark", json!({ "page": "#111111" }))
        .await
        .unwrap();
    assert_eq!(
        theme,
        [
            theme_call(7, json!({ "dark": { "page": "#101010" } })),
            theme_call(8, json!({ "dark": { "accent": "#111111" } })),
        ]
    );
    let settings = VaultConfig {
        daily_dir: "journal".into(),
        daily_format: "YYYY-MM".into(),
        templates_dir: "tpl".into(),
        ..VaultConfig::default()
    };
    assert_eq!(m.settings, settings);

    let keys: Vec<_> = (m.keys.iter())
        .map(|k| (k.command.as_str(), k.keys.join(" or ")))
        .collect();
    assert_eq!(
        keys,
        [
            ("ext:hello", "cmd-alt-y or f5".into()),
            ("new-note", "cmd-n".into()),
            ("bold", String::new()),
        ]
    );

    let daily = rt
        .eval_daily_note(json!({ "year": 2026, "month": 3, "day": 7 }))
        .await
        .unwrap();
    assert_eq!(
        daily,
        Some(DailyNoteSpec {
            path: "daily/2026-03-07.md".into(),
            template: Some("templates/daily.md".into()),
        })
    );

    let attach = rt.eval_attachments_dir("notes/foo.md").await.unwrap();
    assert_eq!(attach, Some("assets/notes/foo".into()));

    rt.run_command("hello", "notes/a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(*host.notices.lock().unwrap(), vec!["hi from notes/a.md"]);

    let hook_out = rt
        .emit_hook(
            "note.before_save",
            json!({ "text": "hello   \n" }),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(hook_out, Some(json!({ "text": "hello" })));
}

#[tokio::test]
async fn denied_http_returns_typed_error_and_runtime_stays_healthy() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { block, config, Http } from "rnote";

export default config(function* () {
  yield* block("net", function* () {
    const http = yield* Http;
    const res = yield* http.request("https://example.test");
    return res.body;
  });
  yield* block("ok", () => "still alive");
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    let err = rt
        .eval_block("net", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("denied: network access disabled for this vault"),
        "unexpected error: {err}"
    );
    let ok = rt
        .eval_block("ok", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(ok, CustomBlockOutput::Text("still alive".into()));
}

#[tokio::test]
async fn stage_then_swap_preserves_previous_config_on_error() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let good = r##"
import { block, command, config, theme } from "rnote";

export default config(function* () {
  yield* theme(() => ({ base: "Ocean" }));
  yield* command("ping", () => {});
  yield* block("good", () => "v1");
});
"##;
    rt.reload_from_source(good, None).await.unwrap();

    let broken = r#"
import { block, config } from "rnote";

export default config(function* () {
  yield* block("mermaid", () => "illegal override");
});
"#;
    let err = rt.reload_from_source(broken, None).await.unwrap_err();
    assert!(err.to_string().contains("mermaid"), "unexpected: {err}");

    let syntax_err = r#"export default config(function* () { syntax error here"#;
    assert!(rt.reload_from_source(syntax_err, None).await.is_err());

    let m = rt.manifest();
    assert_eq!(m.blocks, vec!["good"]);
    assert_eq!(m.commands, vec!["ping"]);
    assert!(m.has_theme);

    let out = rt
        .eval_block("good", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(out, CustomBlockOutput::Text("v1".into()));
    assert_eq!(
        rt.eval_theme("light", json!({})).await.unwrap(),
        [theme_call(5, json!({ "base": "Ocean" }))]
    );
}

#[tokio::test]
async fn relative_imports_work_while_escapes_and_symlinks_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let helper_path = dir.path().join("helper.ts");
    let escape_path = outside.path().join("secret.ts");
    std::fs::write(
        &helper_path,
        "export function shout(s: string): string { return s.toUpperCase(); }\n",
    )
    .unwrap();
    std::fs::write(&escape_path, "export const secret = 'nope';\n").unwrap();

    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let ok_cfg = r#"
import { block, config } from "rnote";
import { shout } from "./helper.ts";

export default config(function* () {
  yield* block("up", (src: string) => shout(src));
});
"#;
    rt.reload_from_source(ok_cfg, Some(dir.path()))
        .await
        .unwrap();
    let out = rt
        .eval_block("up", "hello", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(out, CustomBlockOutput::Text("HELLO".into()));

    for ext in ["TS", "MTS", "TSX"] {
        let name = format!("typed.{ext}");
        std::fs::copy(&helper_path, dir.path().join(&name)).unwrap();
        let config = ok_cfg.replace("helper.ts", &name);
        rt.reload_from_source(&config, Some(dir.path()))
            .await
            .unwrap();
        let out = rt
            .eval_block("up", "hello", "a.md", Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(out, CustomBlockOutput::Text("HELLO".into()));
    }

    let escape_cfg = r#"
import { block, config } from "rnote";
import { secret } from "../escape.ts";
export default config(function* () {
  yield* block("x", () => secret);
});
"#;
    assert!(
        rt.reload_from_source(escape_cfg, Some(dir.path()))
            .await
            .is_err()
    );

    #[cfg(unix)]
    {
        let link_path = dir.path().join("linked.ts");
        std::os::unix::fs::symlink(&escape_path, &link_path).unwrap();
        let sym_cfg = r#"
import { block, config } from "rnote";
import { secret } from "./linked.ts";
export default config(function* () {
  yield* block("x", () => secret);
});
"#;
        assert!(
            rt.reload_from_source(sym_cfg, Some(dir.path()))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn infinite_loop_in_block_and_setup_returns_timeout() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { block, config } from "rnote";

export default config(function* () {
  yield* block("spin", () => {
    while (true) {}
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();

    let start = Instant::now();
    let err = rt
        .eval_block("spin", "", "a.md", Duration::from_millis(120))
        .await
        .unwrap_err();
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "block spin took too long: {:?}",
        start.elapsed()
    );
    assert!(
        matches!(err, ExtError::Timeout(_)),
        "expected Timeout, got: {err:?}"
    );

    let spin_setup = r#"
import { config } from "rnote";

export default config(function* () {
  while (true) {}
});
"#;
    let start = Instant::now();
    let err = rt.reload_from_source(spin_setup, None).await.unwrap_err();
    assert!(
        start.elapsed() < Duration::from_secs(8),
        "setup spin took too long: {:?}",
        start.elapsed()
    );
    assert!(
        matches!(err, ExtError::Timeout(_)),
        "expected Timeout from setup loop, got: {err:?}"
    );
}

#[tokio::test]
async fn a_wrong_config_says_what_to_do_and_keeps_the_one_before() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let good = r#"
import { block, config } from "rnote";

export default config(function* () {
  yield* block("ok", () => "still-good");
});
"#;
    rt.reload_from_source(good, None).await.unwrap();

    for (bad, why) in [
        (
            r#"export default async () => {};"#,
            "__entry__.ts must export one function*",
        ),
        (
            r#"export default { dailyDir: "journal" };"#,
            "such as: export default config(function*",
        ),
        (r#"export const x = 1;"#, "must export one function*"),
        (
            r#"import { config } from "rnote"; export default config(() => {});"#,
            "config needs a function*",
        ),
        (
            "import { block, config, theme } from \"rnote\";\nexport default config(function* () {\n  yield* theme({});\n  block(\"ok\", () => \"lost\");\n});",
            "not added: block (__entry__.ts:4). Write yield* before each",
        ),
        (
            "import { command, config } from \"rnote\";\nexport default config(function* () {\n  yield* command(\"a\", () => {});\n  yield* command(\"a\", () => {});\n});",
            "two commands have the name \"a\" (__entry__.ts:3 and __entry__.ts:4)",
        ),
        (
            r#"import { config, daily } from "rnote"; export default config(function* () { yield* daily({ folder: "x" }); });"#,
            "daily has no \"folder\". It has dir, format, template",
        ),
        (
            r#"import { attachments, config } from "rnote"; export default config(function* () { yield* attachments("../x"); });"#,
            "attachments must not contain '..'",
        ),
        (
            r#"import { config, slot } from "rnote";
            const one = slot("one", (all) => { if (all.length > 1) throw new Error("only one"); });
            export default config(function* () { yield* one.add(1); yield* one.add(2); });"#,
            "only one",
        ),
        (
            r#"import { config, slot } from "rnote";
            const words = slot("words");
            export default config(function* () { yield* words.add("a"); yield* words.get; });"#,
            "read words in a handler",
        ),
        (
            r#"import { slot } from "rnote";
            slot("words", (all) => { if (all.length === 0) throw new Error("no words"); });
            export default function* () {}"#,
            "no words",
        ),
    ] {
        let err = rt.reload_from_source(bad, None).await.unwrap_err();
        assert!(err.to_string().contains(why), "{bad}\ngot: {err}");
    }

    let out = rt
        .eval_block("ok", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(out, CustomBlockOutput::Text("still-good".into()));
}

#[tokio::test]
async fn failed_reload_cannot_pollute_host_api_or_leave_timers() {
    let host = Arc::new(MockHost::default());
    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let good = r#"
import { block, config } from "rnote";

export default config(function* () {
  yield* block("ping", () => "pong-v1");
});
"#;
    rt.reload_from_source(good, None).await.unwrap();

    let poisoned = r#"
import { config } from "rnote";

export default config(function* () {
  globalThis.__rnote_host_api.runBlock = () => Promise.resolve("poisoned");
  setTimeout(() => {
    globalThis.__rnote_native.uiNotice("stale-timer-fired");
    console.error("stale-timer-fired");
  }, 40);
  throw new Error("boom during setup");
});
"#;
    assert!(rt.reload_from_source(poisoned, None).await.is_err());

    tokio::time::sleep(Duration::from_millis(120)).await;

    let out = rt
        .eval_block("ping", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(out, CustomBlockOutput::Text("pong-v1".into()));
    assert!(
        host.notices.lock().unwrap().is_empty(),
        "stale timer called host: {:?}",
        host.notices.lock().unwrap()
    );
    assert!(
        !rt.logs()
            .iter()
            .any(|l| l.message.contains("stale-timer-fired")),
        "stale timer logged: {:?}",
        rt.logs()
    );
}

#[tokio::test]
async fn repeated_reloads_of_large_module_do_not_oom() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let pad = "a".repeat(100 * 1024);
    for i in 0..50 {
        let cfg = format!(
            r#"
import {{ block, config }} from "rnote";
const PAYLOAD = "{pad}";
export default config(function* () {{
  yield* block("size", () => `${{{i}}}:${{PAYLOAD.length}}`);
}});
"#
        );
        rt.reload_from_source(&cfg, None).await.unwrap();
    }
    let out = rt
        .eval_block("size", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(out, CustomBlockOutput::Text("49:102400".into()));
}

#[tokio::test]
async fn log_buffer_truncates_entries_and_caps_total_bytes() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { block, config } from "rnote";

export default config(function* () {
  yield* block("spam", () => {
    const big = "é".repeat(10_000);
    for (let i = 0; i < 120; i++) {
      console.log(big);
    }
    return "done";
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    rt.eval_block("spam", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();

    let logs = rt.logs();
    assert!(!logs.is_empty());
    let total: usize = logs.iter().map(|e| e.message.len()).sum();
    for entry in &logs {
        assert!(
            entry.message.len() <= 8 * 1024,
            "entry exceeded 8 KiB: {}",
            entry.message.len()
        );
    }
    assert!(
        total <= 512 * 1024,
        "total log bytes exceeded 512 KiB: {total}"
    );
}

/// Runs `cfg` with `files` in a folder and gives what its block `out` says.
async fn out_of(files: &[(&str, &str)], cfg: &str) -> Result<CustomBlockOutput, ExtError> {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await?;
    rt.reload_from_source(cfg, Some(dir.path())).await?;
    rt.eval_block("out", "", "a.md", Duration::from_secs(2))
        .await
}

#[tokio::test]
async fn an_import_of_a_folder_takes_its_index_and_starts_there() {
    let files = [
        (
            "theme/index.ts",
            "import { ink } from './colors';\nimport { dark } from './dark';\nexport const all = `${ink} ${dark}`;\n",
        ),
        ("theme/colors.ts", "export const ink = 'inner';\n"),
        ("theme/dark/index.js", "export const dark = 'dark';\n"),
        ("colors.ts", "export const ink = 'outer';\n"),
        ("both.ts", "export const who = 'file';\n"),
        ("both/index.ts", "export const who = 'folder';\n"),
        ("both/up.ts", "export { who } from './';\n"),
    ];
    let cfg = r#"
import { block, config } from "rnote";
import { all } from "./theme";
import { who } from "./both";
import { who as inner } from "./both/";
import { who as up } from "./both/up";
export default config(function* () {
  yield* block("out", () => `${all} ${who} ${inner} ${up}`);
});
"#;
    let out = out_of(&files, cfg).await.unwrap();
    assert_eq!(
        out,
        CustomBlockOutput::Text("inner dark file folder folder".into())
    );

    let cfg = "import './empty';\nexport default function* () {}\n";
    let err = out_of(&[("empty/note.txt", "")], cfg).await.unwrap_err();
    assert!(err.to_string().contains("not found: empty"), "{err}");
}

#[tokio::test]
async fn a_trailing_slash_keeps_the_same_index_script() {
    let files = [
        ("theme/index", "export const seen = [];"),
        ("theme/index.ts", "export const seen = [];"),
    ];
    let cfg = r#"
import { block, config } from "rnote";
import { seen as a } from "./theme";
import { seen as b } from "./theme/";
import { seen as c } from "./theme/.";
import { seen as d } from "./theme/index.ts";
export default config(function* () {
  yield* block("out", () => String(a === b && b === c && c === d));
});
"#;
    assert_eq!(
        out_of(&files, cfg).await.unwrap(),
        CustomBlockOutput::Text("true".into())
    );
}

#[tokio::test]
async fn a_trailing_slash_never_searches_a_second_index_folder() {
    let nested = [("theme/index/index.ts", "export const seen = [];")];
    let cfg = "import './theme/'; export default function* () {}";
    let err = out_of(&nested, cfg).await.unwrap_err().to_string();
    assert!(err.contains("not found: theme"), "{err}");
}

#[tokio::test]
async fn imports_must_match_the_case_of_each_folder_and_file() {
    let files = [("theme/index.ts", "export const seen = [];")];
    for name in ["Theme/index.ts", "theme/Index.ts"] {
        let cfg = format!("import './theme'; import './{name}'; export default function* () {{}}");
        let err = out_of(&files, &cfg).await.unwrap_err().to_string();
        assert!(err.contains(name) && err.contains("on the disk"), "{err}");
    }
}

#[tokio::test]
async fn one_file_loads_once_under_all_its_names() {
    let files = [("count/index.ts", "export const seen: number[] = [];\n")];
    let cfg = r#"
import { block, config } from "rnote";
import { seen as a } from "./count";
import { seen as b } from "./count/index";
import { seen as c } from "./count/index.ts";
import { seen as d } from "./count/";
export default config(function* () {
  yield* block("out", () => String(a === b && b === c && c === d));
});
"#;
    let out = out_of(&files, cfg).await.unwrap();
    assert_eq!(out, CustomBlockOutput::Text("true".into()));
}

#[cfg(unix)]
#[tokio::test]
async fn an_import_of_a_linked_folder_or_index_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("index.ts"), "export const a = 1;\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("theme")).unwrap();
    std::fs::create_dir(dir.path().join("real")).unwrap();
    let index = outside.path().join("index.ts");
    std::os::unix::fs::symlink(index, dir.path().join("real/index.ts")).unwrap();
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    for name in ["theme", "real"] {
        let cfg =
            format!("import {{ a }} from './{name}';\nexport default function* () {{ a; }}\n");
        let err = rt.reload_from_source(&cfg, Some(dir.path())).await;
        assert!(err.unwrap_err().to_string().contains("symlink"), "{name}");
    }
}

#[tokio::test]
async fn ts_aliases_export_type_from_and_dotted_relative_imports_work() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("helper.ts"),
        "export type Foo = { n: number };\nexport const answer = 42;\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("theme.dark.ts"),
        "export const bg = '#101010';\n",
    )
    .unwrap();

    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { Effect as E } from "effect";
import { block, config } from "rnote";
import { answer as ans } from "./helper";
import { bg } from "./theme.dark";
export { ans as exportedAnswer };
export type { Foo } from "./helper";

export default config(function* () {
  yield* block("check", () => E.succeed(`${ans}:${bg}`));
});
"#;
    let stripped = strip_typescript_module(cfg);
    assert!(stripped.contains("Effect as E"), "got:\n{stripped}");
    assert!(
        stripped.contains("ans as exportedAnswer"),
        "got:\n{stripped}"
    );
    assert!(!stripped.contains("export type"), "got:\n{stripped}");
    assert!(
        !stripped.contains("from \"./helper\";\n\nexport default"),
        "got:\n{stripped}"
    );

    rt.reload_from_source(cfg, Some(dir.path())).await.unwrap();
    let out = rt
        .eval_block("check", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(out, CustomBlockOutput::Text("42:#101010".into()));
}

#[tokio::test]
async fn multi_module_reload_coexists_and_runs_slash_and_var() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let m1 = ModuleSource {
        name: "first.ts".into(),
        source: r#"
import { block, on, slash, variable } from "rnote";

export default function* () {
    yield* block("a", () => "from-first");
    yield* slash("hi", (ctx) => `hello ${ctx.notePath}`);
    yield* variable("who", (ctx) => `user:${ctx.notePath}`);
    yield* on("note.save", (p: { log: string[] }) => ({ log: [...p.log, "first"] }));
}
"#
        .into(),
        base_dir: None,
        files: None,
        global: false,
    };
    let m2 = ModuleSource {
        name: "second.ts".into(),
        source: r#"
import { block, on } from "rnote";

export default function* () {
    yield* block("b", () => "from-second");
    yield* on("note.save", (p: { log: string[] }) => ({ log: [...p.log, "second"] }));
}
"#
        .into(),
        base_dir: None,
        files: None,
        global: false,
    };

    let manifest = rt.reload_modules(&[m1, m2]).await.unwrap();
    assert_eq!(manifest.blocks, vec!["a", "b"]);
    assert_eq!(manifest.slashes, vec!["hi"]);
    assert_eq!(manifest.vars, vec!["who"]);

    assert_eq!(
        rt.eval_block("a", "", "n.md", Duration::from_secs(2))
            .await
            .unwrap(),
        CustomBlockOutput::Text("from-first".into())
    );
    assert_eq!(
        rt.eval_block("b", "", "n.md", Duration::from_secs(2))
            .await
            .unwrap(),
        CustomBlockOutput::Text("from-second".into())
    );
    assert_eq!(
        rt.run_slash("hi", "notes/x.md").await.unwrap(),
        Some("hello notes/x.md".into())
    );
    assert_eq!(rt.run_slash("missing", "notes/x.md").await.unwrap(), None);
    assert_eq!(
        rt.run_var("who", json!({ "notePath": "notes/x.md" }))
            .await
            .unwrap(),
        Some("user:notes/x.md".into())
    );
    assert_eq!(
        rt.emit_hook("note.save", json!({ "log": [] }), Duration::from_secs(2))
            .await
            .unwrap(),
        Some(json!({ "log": ["first", "second"] }))
    );
}

#[tokio::test]
async fn user_error_containing_timed_out_is_not_classified_as_timeout() {
    struct TimeoutMsgHost;
    impl ExtHost for TimeoutMsgHost {
        fn vault_read(&self, _: String) -> HostFuture<'_, String> {
            Box::pin(async { Err(ExtError::Host("vault backend timed out".into())) })
        }
        fn vault_write(&self, _: String, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn vault_create(&self, _: String, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn vault_query(&self, _: Option<Value>) -> HostFuture<'_, Value> {
            Box::pin(async { Ok(Value::Array(Vec::new())) })
        }
        fn vault_list(&self, _: Option<String>) -> HostFuture<'_, Vec<String>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn editor_open(&self, _window: u64, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn editor_insert(&self, _window: u64, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn editor_active_note(&self, _window: u64) -> HostFuture<'_, Option<String>> {
            Box::pin(async { Ok(None) })
        }
        fn http_request(&self, _: HttpRequest) -> HostFuture<'_, HttpResponse> {
            Box::pin(async { Err(ExtError::Host("remote host timed out".into())) })
        }
        fn ui_notice(&self, _window: u64, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn storage_get(&self, _mixed: bool, _: String) -> HostFuture<'_, Option<Value>> {
            Box::pin(async { Ok(None) })
        }
        fn storage_set(&self, _mixed: bool, _: String, _: Value) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn storage_delete(&self, _mixed: bool, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
    }

    let rt = ExtRuntime::new(Arc::new(TimeoutMsgHost)).await.unwrap();
    let cfg = r#"
import { block, config, Http } from "rnote";

export default config(function* () {
  yield* block("user_err", () => {
    throw new Error("upstream service timed out while reading cache");
  });
  yield* block("host_err", function* () {
    const http = yield* Http;
    return (yield* http.request("https://example.test")).body;
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();

    let err = rt
        .eval_block("user_err", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ExtError::Js(_)),
        "expected ExtError::Js, got: {err:?}"
    );

    let err = rt
        .eval_block("host_err", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ExtError::Host(_)),
        "expected ExtError::Host, got: {err:?}"
    );
}

#[tokio::test]
async fn sparse_huge_array_length_is_safely_clamped_or_rejected() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { block, config } from "rnote";

export default config(function* () {
  yield* block("bad_len", () => {
    const arr = [];
    arr.length = 0xffffffff;
    return { kind: "list", items: arr };
  });
  yield* block("neg_len", () => {
    return { kind: "list", items: { length: -5 } };
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();

    let res = rt
        .eval_block("bad_len", "", "a.md", Duration::from_secs(1))
        .await;
    match res {
        Ok(CustomBlockOutput::List(items)) => assert!(items.len() <= 200),
        Err(ExtError::Js(_) | ExtError::Output(_)) => {}
        other => panic!("unexpected result for bad_len: {other:?}"),
    }

    let err = rt
        .eval_block("neg_len", "", "a.md", Duration::from_secs(1))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ExtError::Output(_)),
        "expected Output error, got: {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_calls_with_different_timeouts_do_not_clobber_each_other() {
    let rt = Arc::new(ExtRuntime::new(Arc::new(NoopHost)).await.unwrap());
    let cfg = r#"
import { Effect } from "effect";
import { block, config } from "rnote";

export default config(function* () {
  yield* block("slow_ok", function* () {
    yield* Effect.sleep("120 millis");
    const end = performance.now() + 80;
    while (performance.now() < end) {}
    return { kind: "text", text: "done" };
  });
  yield* block("short_spin", () => {
    const end = performance.now() + 250;
    while (performance.now() < end) {}
    return { kind: "text", text: "never" };
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();

    let rt_a = rt.clone();
    let rt_b = rt.clone();
    let (res_a, res_b) = tokio::join!(
        rt_a.eval_block("slow_ok", "", "a.md", Duration::from_secs(2)),
        async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            rt_b.eval_block("short_spin", "", "a.md", Duration::from_millis(80))
                .await
        }
    );

    assert_eq!(res_a.unwrap(), CustomBlockOutput::Text("done".into()));
    assert!(
        matches!(res_b, Err(ExtError::Timeout(_))),
        "expected shorter call to time out cleanly, got: {res_b:?}"
    );
}

struct SlowWriteHost {
    writes: Arc<std::sync::atomic::AtomicUsize>,
}

impl ExtHost for SlowWriteHost {
    fn vault_read(&self, _path: String) -> HostFuture<'_, String> {
        Box::pin(async { Ok(String::new()) })
    }
    fn vault_write(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
        let writes = self.writes.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
    }
    fn vault_create(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn vault_query(&self, _filter: Option<serde_json::Value>) -> HostFuture<'_, serde_json::Value> {
        Box::pin(async { Ok(serde_json::json!([])) })
    }
    fn vault_list(&self, _folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn editor_open(&self, _window: u64, _path: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn editor_insert(&self, _window: u64, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn editor_active_note(&self, _window: u64) -> HostFuture<'_, Option<String>> {
        Box::pin(async { Ok(None) })
    }
    fn http_request(&self, _req: HttpRequest) -> HostFuture<'_, HttpResponse> {
        Box::pin(async { Err(ExtError::Host("denied".into())) })
    }
    fn ui_notice(&self, _window: u64, _message: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn storage_get(&self, _mixed: bool, _key: String) -> HostFuture<'_, Option<serde_json::Value>> {
        Box::pin(async { Ok(None) })
    }
    fn storage_set(
        &self,
        _mixed: bool,
        _key: String,
        _value: serde_json::Value,
    ) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn storage_delete(&self, _mixed: bool, _key: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_out_host_write_does_not_land_later() {
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let host = Arc::new(SlowWriteHost {
        writes: writes.clone(),
    });
    let rt = ExtRuntime::new(host).await.unwrap();
    let cfg = r#"
import { block, config, Vault } from "rnote";

export default config(function* () {
  yield* block("slow_write", function* () {
    const vault = yield* Vault;
    yield* vault.write("a.md", "late");
    return { kind: "text", text: "wrote" };
  });
  yield* block("ok", () => ({ kind: "text", text: "ok" }));
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();

    let err = rt
        .eval_block("slow_write", "", "a.md", Duration::from_millis(80))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ExtError::Timeout(_)),
        "expected Timeout, got: {err:?}"
    );

    tokio::time::sleep(Duration::from_millis(550)).await;
    let ok = rt
        .eval_block("ok", "", "a.md", Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(ok, CustomBlockOutput::Text("ok".into()));
    assert_eq!(
        writes.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "timed-out vault.write must not land later"
    );
}

#[tokio::test]
async fn workspace_service_reads_state_and_dispatches_actions() {
    let host = Arc::new(MockHost::default());
    let initial = json!({
        "panes": [{ "id": 0, "tabs": ["a.md"], "active": 0, "focused": true }],
        "sidebarOpen": true,
        "rightPanelOpen": false,
    });
    *host.workspace_snapshot.lock().unwrap() = initial.clone();

    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let cfg = r#"
import { command, config, Storage, Workspace } from "rnote";

export default config(function* () {
  yield* command("arrange", function* () {
    const ws = yield* Workspace;
    const storage = yield* Storage;
    const state = yield* ws.state();
    yield* storage.set("state", state);
    yield* ws.openTab("b.md", { split: "right" });
    yield* ws.split("down");
    yield* ws.focusPane("left");
    yield* ws.closeTab("a.md");
    yield* ws.closeTab();
    yield* ws.toggleSidebar(false);
    yield* ws.toggleSidebar();
    yield* ws.toggleRightPanel(true);
    yield* ws.toggleRightPanel();
    yield* ws.openPane("outline", { split: "down" });
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    rt.run_command("arrange", "a.md", Duration::from_secs(2))
        .await
        .unwrap();

    assert_eq!(host.storage.lock().unwrap().get("state"), Some(&initial));
    assert_eq!(
        *host.workspace_actions.lock().unwrap(),
        vec![
            WorkspaceAction::OpenTab {
                path: "b.md".into(),
                split: Some("right".into()),
            },
            WorkspaceAction::Split {
                direction: "down".into(),
            },
            WorkspaceAction::FocusPane {
                direction: "left".into(),
            },
            WorkspaceAction::CloseTab {
                path: Some("a.md".into()),
            },
            WorkspaceAction::CloseTab { path: None },
            WorkspaceAction::ToggleSidebar { open: Some(false) },
            WorkspaceAction::ToggleSidebar { open: None },
            WorkspaceAction::ToggleRightPanel { open: Some(true) },
            WorkspaceAction::ToggleRightPanel { open: None },
            WorkspaceAction::OpenPane {
                id: "outline".into(),
                split: Some("down".into()),
            },
        ]
    );
    assert!(RNOTE_DTS.contains("export interface WorkspaceService"));
    assert!(RNOTE_DTS.contains("export const Workspace:"));
}

#[tokio::test]
async fn surfaces_register_in_manifest_with_metadata() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { config, pane, panel, status } from "rnote";

export default config(function* () {
  yield* panel("stats", {
    title: "Stats",
    side: "bottom",
    render: () => ({ kind: "text", text: "ok" }),
  });
  yield* panel("default_side", {
    title: "Default Side",
    render: () => ({ kind: "divider" }),
  });
  yield* pane("game", {
    title: "Game",
    tickMs: 5,
    onKey: () => {},
    onTick: () => {},
    render: () => ({ kind: "text", text: "frame" }),
  });
  yield* pane("slow_pane", {
    title: "Slow",
    tickMs: 999999,
    render: () => ({ kind: "text", text: "slow" }),
  });
  yield* status("clock", {
    align: "left",
    render: () => ({ kind: "badge", text: "12:00" }),
  });
  yield* status("default_align", {
    render: () => ({ kind: "badge", text: "ok" }),
  });
});
"#;
    let m = rt.reload_from_source(cfg, None).await.unwrap();
    assert_eq!(
        m.panels,
        vec![
            PanelSpec {
                id: "stats".into(),
                title: "Stats".into(),
                side: PanelSide::Bottom,
            },
            PanelSpec {
                id: "default_side".into(),
                title: "Default Side".into(),
                side: PanelSide::Right,
            },
        ]
    );
    assert_eq!(
        m.panes,
        vec![
            PaneSpec {
                id: "game".into(),
                title: "Game".into(),
                has_key: true,
                has_pointer: false,
                tick_ms: Some(16),
            },
            PaneSpec {
                id: "slow_pane".into(),
                title: "Slow".into(),
                has_key: false,
                has_pointer: false,
                tick_ms: Some(60_000),
            },
        ]
    );
    assert_eq!(
        m.statuses,
        vec![
            StatusSpec {
                id: "clock".into(),
                align: StatusAlign::Left,
            },
            StatusSpec {
                id: "default_align".into(),
                align: StatusAlign::Right,
            },
        ]
    );
    assert!(RNOTE_DTS.contains("toggleBottomPanel"));
    assert!(RNOTE_DTS.contains("export type UiNode"));
    assert!(RNOTE_DTS.contains("export type CanvasShape"));
}

#[tokio::test]
async fn surfaces_render_ui_tree_canvas_and_handle_interactions() {
    let host = Arc::new(MockHost::default());
    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let cfg = r##"
import { config, pane, panel, status, Workspace } from "rnote";

export default config(function* () {
  let count = 0;
  let lastKey = "";
  let elapsed = 0;

  yield* panel("counter", {
    title: "Counter",
    side: "bottom",
    onAction: function* (action, payload: { delta?: number } | null) {
      if (action === "inc") {
        count += payload && payload.delta ? payload.delta : 1;
      } else if (action === "toggle") {
        const ws = yield* Workspace;
        yield* ws.toggleBottomPanel(false);
      }
    },
    render: (ctx: { notePath: string }) => ({
      kind: "col",
      gap: 4,
      children: [
        {
          kind: "row",
          gap: 8,
          children: [
            { kind: "text", text: `${ctx.notePath}:${count}`, bold: true, muted: false, mono: true },
            { kind: "badge", text: "live", tone: "accent" },
            { kind: "button", label: "+2", action: "inc", payload: { delta: 2 } },
          ],
        },
        { kind: "divider" },
        { kind: "link", label: "Open", path: "notes/a.md" },
        { kind: "kv", entries: [["count", String(count)]] },
        { kind: "list", items: ["one", "two"] },
        {
          kind: "table",
          columns: ["k", "v"],
          rows: [["count", String(count)]],
          links: ["notes/a.md"],
        },
      ],
    }),
  });

  yield* pane("canvas_demo", {
    title: "Canvas",
    tickMs: 16,
    onKey: (key: string) => {
      lastKey = key;
      if (key === "space") count += 10;
    },
    onTick: (dtMs: number) => {
      elapsed += dtMs;
    },
    render: () => {
      const pixels = new Uint8Array([
        255, 0, 0, 255,   0, 255, 0, 255,
        0, 0, 255, 255,   255, 255, 255, 255,
      ]);
      return {
        kind: "canvas",
        width: 2,
        height: 2,
        shapes: [
          { kind: "rect", x: 0, y: 0, w: 2, h: 2, fill: "#112233", stroke: "#ffffff", strokeWidth: 1 },
          { kind: "line", x1: 0, y1: 0, x2: 2, y2: 2, stroke: "#ff0000", strokeWidth: 0.5 },
          { kind: "circle", cx: 1, cy: 1, r: 1, fill: "#00ff00" },
          { kind: "text", x: 0, y: 1, text: `${lastKey}:${Math.round(elapsed)}:${count}`, color: "#ffffff", size: 12 },
        ],
        rgba: pixels,
      };
    },
  });

  yield* status("badge", {
    align: "right",
    onAction: (action: string) => {
      if (action === "reset") count = 0;
    },
    render: () => ({ kind: "text", text: `c=${count}` }),
  });
});
"##;
    rt.reload_from_source(cfg, None).await.unwrap();

    let node = rt
        .render_surface(
            SurfaceKind::Panel,
            "counter",
            json!({ "notePath": "n.md" }),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(
        node,
        UiNode::Col {
            gap: 4.0,
            children: vec![
                UiNode::Row {
                    gap: 8.0,
                    children: vec![
                        UiNode::Text {
                            text: "n.md:0".into(),
                            muted: false,
                            bold: true,
                            mono: true,
                        },
                        UiNode::Badge {
                            text: "live".into(),
                            tone: Some("accent".into()),
                        },
                        UiNode::Button {
                            label: "+2".into(),
                            action: "inc".into(),
                            payload: Some(json!({ "delta": 2 })),
                        },
                    ],
                },
                UiNode::Divider,
                UiNode::Link {
                    label: "Open".into(),
                    path: "notes/a.md".into(),
                },
                UiNode::Kv {
                    entries: vec![("count".into(), "0".into())],
                },
                UiNode::List {
                    items: vec!["one".into(), "two".into()],
                },
                UiNode::Table {
                    columns: vec!["k".into(), "v".into()],
                    rows: vec![vec!["count".into(), "0".into()]],
                    links: vec![Some("notes/a.md".into())],
                },
            ],
        }
    );

    rt.dispatch_surface_action(
        SurfaceKind::Panel,
        "counter",
        "inc",
        json!({ "delta": 2 }),
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    rt.dispatch_surface_action(
        SurfaceKind::Panel,
        "counter",
        "toggle",
        Value::Null,
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    assert_eq!(
        *host.workspace_actions.lock().unwrap(),
        vec![WorkspaceAction::ToggleBottomPanel { open: Some(false) }]
    );

    rt.dispatch_surface_key("canvas_demo", "space", Duration::from_secs(2))
        .await
        .unwrap();
    rt.tick_surface("canvas_demo", 16.0, Duration::from_secs(2))
        .await
        .unwrap();

    let canvas = rt
        .render_surface(
            SurfaceKind::Pane,
            "canvas_demo",
            Value::Null,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(
        canvas,
        UiNode::Canvas {
            width: 2,
            height: 2,
            shapes: vec![
                CanvasShape::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 2.0,
                    h: 2.0,
                    fill: Some("#112233".into()),
                    stroke: Some("#ffffff".into()),
                    stroke_width: Some(1.0),
                },
                CanvasShape::Line {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 2.0,
                    y2: 2.0,
                    stroke: Some("#ff0000".into()),
                    stroke_width: Some(0.5),
                },
                CanvasShape::Circle {
                    cx: 1.0,
                    cy: 1.0,
                    r: 1.0,
                    fill: Some("#00ff00".into()),
                    stroke: None,
                    stroke_width: None,
                },
                CanvasShape::Text {
                    x: 0.0,
                    y: 1.0,
                    text: "space:16:12".into(),
                    color: Some("#ffffff".into()),
                    size: Some(12.0),
                },
            ],
            rgba: Some(vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ]),
        }
    );

    let status_before = rt
        .render_surface(
            SurfaceKind::Status,
            "badge",
            Value::Null,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(
        status_before,
        UiNode::Text {
            text: "c=12".into(),
            muted: false,
            bold: false,
            mono: false,
        }
    );
    rt.dispatch_surface_action(
        SurfaceKind::Status,
        "badge",
        "reset",
        Value::Null,
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    let status_after = rt
        .render_surface(
            SurfaceKind::Status,
            "badge",
            Value::Null,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(
        status_after,
        UiNode::Text {
            text: "c=0".into(),
            muted: false,
            bold: false,
            mono: false,
        }
    );
}

#[tokio::test]
async fn surface_parser_enforces_canvas_depth_and_float_bounds() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { config, pane } from "rnote";

export default config(function* () {
  yield* pane("too_big", {
    title: "Big",
    render: () => ({ kind: "canvas", width: 513, height: 10, shapes: [] }),
  });
  yield* pane("bad_rgba", {
    title: "Bad RGBA",
    render: () => ({ kind: "canvas", width: 2, height: 2, shapes: [], rgba: new Uint8Array(8) }),
  });
  yield* pane("ab_rgba", {
    title: "ArrayBuffer RGBA",
    render: () => {
      const buf = new ArrayBuffer(4);
      new Uint8Array(buf).set([1, 2, 3, 4]);
      return { kind: "canvas", width: 1, height: 1, shapes: [], rgba: buf };
    },
  });
  yield* pane("nan_shape", {
    title: "NaN",
    render: () => ({
      kind: "canvas",
      width: 4,
      height: 4,
      shapes: [{ kind: "rect", x: NaN, y: 0, w: 1, h: 1 }],
    }),
  });
  yield* pane("neg_dim", {
    title: "Neg",
    render: () => ({ kind: "canvas", width: -4, height: 4, shapes: [] }),
  });
  yield* pane("deep", {
    title: "Deep",
    render: () => {
      let node = { kind: "text", text: "leaf" };
      for (let i = 0; i < 12; i++) {
        node = { kind: "col", gap: 0, children: [node] };
      }
      return node;
    },
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();

    for id in ["too_big", "bad_rgba", "nan_shape", "neg_dim", "deep"] {
        let err = rt
            .render_surface(SurfaceKind::Pane, id, Value::Null, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(
            matches!(err, ExtError::Output(_)),
            "expected ExtError::Output for {id}, got: {err:?}"
        );
    }

    let ok_ab = rt
        .render_surface(
            SurfaceKind::Pane,
            "ab_rgba",
            Value::Null,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(
        ok_ab,
        UiNode::Canvas {
            width: 1,
            height: 1,
            shapes: vec![],
            rgba: Some(vec![1, 2, 3, 4]),
        }
    );
}

#[tokio::test]
async fn input_node_parses_and_enforces_required_and_bounded_fields() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { config, panel } from "rnote";

export default config(function* () {
  yield* panel("inputs", {
    title: "Inputs",
    render: () => ({
      kind: "col",
      children: [
        {
          kind: "input",
          id: "search",
          value: "hello",
          placeholder: "Type here",
          submitAction: "submit_search",
        },
        {
          kind: "input",
          id: "minimal",
          submitAction: "submit_minimal",
        },
      ],
    }),
  });
  yield* panel("missing_id", {
    title: "Missing ID",
    render: () => ({ kind: "input", submitAction: "go" }),
  });
  yield* panel("empty_id", {
    title: "Empty ID",
    render: () => ({ kind: "input", id: "", submitAction: "go" }),
  });
  yield* panel("missing_action", {
    title: "Missing Action",
    render: () => ({ kind: "input", id: "q" }),
  });
  yield* panel("empty_action", {
    title: "Empty Action",
    render: () => ({ kind: "input", id: "q", submitAction: "   " }),
  });
  yield* panel("long_id", {
    title: "Long ID",
    render: () => ({ kind: "input", id: "a".repeat(129), submitAction: "go" }),
  });
  yield* panel("long_value", {
    title: "Long Value",
    render: () => ({
      kind: "input",
      id: "q",
      value: "v".repeat(4097),
      submitAction: "go",
    }),
  });
  yield* panel("long_placeholder", {
    title: "Long Placeholder",
    render: () => ({
      kind: "input",
      id: "q",
      placeholder: "p".repeat(257),
      submitAction: "go",
    }),
  });
  yield* panel("long_action", {
    title: "Long Action",
    render: () => ({
      kind: "input",
      id: "q",
      submitAction: "s".repeat(129),
    }),
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();

    let node = rt
        .render_surface(
            SurfaceKind::Panel,
            "inputs",
            Value::Null,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(
        node,
        UiNode::Col {
            gap: 0.0,
            children: vec![
                UiNode::Input {
                    id: "search".into(),
                    value: "hello".into(),
                    placeholder: Some("Type here".into()),
                    submit_action: "submit_search".into(),
                },
                UiNode::Input {
                    id: "minimal".into(),
                    value: String::new(),
                    placeholder: None,
                    submit_action: "submit_minimal".into(),
                },
            ],
        }
    );

    let json = serde_json::to_value(UiNode::Input {
        id: "search".into(),
        value: "hello".into(),
        placeholder: Some("Type here".into()),
        submit_action: "submit_search".into(),
    })
    .unwrap();
    assert_eq!(
        json,
        json!({
            "kind": "input",
            "id": "search",
            "value": "hello",
            "placeholder": "Type here",
            "submitAction": "submit_search",
        })
    );

    for id in [
        "missing_id",
        "empty_id",
        "missing_action",
        "empty_action",
        "long_id",
        "long_value",
        "long_placeholder",
        "long_action",
    ] {
        let err = rt
            .render_surface(SurfaceKind::Panel, id, Value::Null, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(
            matches!(err, ExtError::Output(_)),
            "expected ExtError::Output for {id}, got: {err:?}"
        );
    }
    assert!(RNOTE_DTS.contains("submitAction: string;"));
}

#[tokio::test]
async fn pane_pointer_events_update_state_and_validate_inputs() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { config, pane } from "rnote";

export default config(function* () {
  let events: string[] = [];

  yield* pane("draw", {
    title: "Draw",
    onPointer: (ev) => {
      events.push(`${ev.kind}:${ev.x},${ev.y}:${ev.button}`);
    },
    render: () => ({ kind: "text", text: events.join("|") }),
  });
  yield* pane("static_pane", {
    title: "Static",
    render: () => ({ kind: "text", text: "ok" }),
  });
});
"#;
    let m = rt.reload_from_source(cfg, None).await.unwrap();
    assert_eq!(
        m.panes,
        vec![
            PaneSpec {
                id: "draw".into(),
                title: "Draw".into(),
                has_key: false,
                has_pointer: true,
                tick_ms: None,
            },
            PaneSpec {
                id: "static_pane".into(),
                title: "Static".into(),
                has_key: false,
                has_pointer: false,
                tick_ms: None,
            },
        ]
    );

    for (kind, x, y, button) in [
        ("down", 10.5, 20.25, 0),
        ("move", 12.0, 21.0, 0),
        ("up", 12.0, 21.0, 2),
    ] {
        rt.dispatch_surface_pointer(
            "draw",
            PointerEvent {
                kind: kind.into(),
                x,
                y,
                button,
            },
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    }

    let rendered = rt
        .render_surface(
            SurfaceKind::Pane,
            "draw",
            Value::Null,
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(
        rendered,
        UiNode::Text {
            text: "down:10.5,20.25:0|move:12,21:0|up:12,21:2".into(),
            muted: false,
            bold: false,
            mono: false,
        }
    );

    rt.dispatch_surface_pointer(
        "static_pane",
        PointerEvent {
            kind: "down".into(),
            x: 0.0,
            y: 0.0,
            button: 0,
        },
        Duration::from_secs(2),
    )
    .await
    .unwrap();

    for bad in [
        PointerEvent {
            kind: "hover".into(),
            x: 1.0,
            y: 1.0,
            button: 0,
        },
        PointerEvent {
            kind: "down".into(),
            x: f32::NAN,
            y: 1.0,
            button: 0,
        },
        PointerEvent {
            kind: "move".into(),
            x: 1.0,
            y: f32::INFINITY,
            button: 0,
        },
    ] {
        let err = rt
            .dispatch_surface_pointer("draw", bad, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(
            matches!(err, ExtError::Output(_)),
            "expected ExtError::Output, got: {err:?}"
        );
    }

    assert!(RNOTE_DTS.contains("export interface PointerEvent"));
    assert!(RNOTE_DTS.contains("hasPointer: boolean;"));
    assert!(RNOTE_DTS.contains("onPointer?:"));
}

#[tokio::test]
async fn set_immediate_runs_in_order_and_can_be_cleared() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let cfg = r#"
import { block, config } from "rnote";

export default config(function* () {
  yield* block("order", async () => {
    const out = [];
    let bad = "";
    try { setImmediate(null); } catch (error) { bad = error.message; }
    setImmediate((v) => out.push(v), "a");
    clearImmediate(setImmediate(() => out.push("cleared")));
    await new Promise((done) => setImmediate(() => { out.push("b"); done(); }));
    await new Promise((done) => setTimeout(done, 5));
    return [bad, ...out].join(" ");
  });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    let out = rt
        .eval_block("order", "", "a.md", Duration::from_secs(2))
        .await
        .unwrap();
    let want = "setImmediate callback must be a function a b";
    assert_eq!(out, CustomBlockOutput::Text(want.into()));
}

#[tokio::test]
async fn an_extension_takes_options_and_opens_a_slot_of_its_own() {
    let host = Arc::new(MockHost::default());
    host.notes
        .lock()
        .unwrap()
        .insert("rules.md".into(), "no tabs".into());
    let rt = ExtRuntime::new(host).await.unwrap();
    let cfg = r#"
import { block, config, slot, Vault } from "rnote";

const linters = slot<(text: string) => string | false>("linters");
const lint = function* ({ name }: { name: string }) {
  yield* linters.add((text) => text.includes("TODO") && "open TODO");
  yield* block(name, function* (source) {
    const all = yield* linters.get;
    return all.map((run) => run(source)).filter(Boolean).join(", ");
  });
};
export default config(function* () {
  yield* lint({ name: "lint" });
  const vault = yield* Vault;
  const note = yield* vault.read("rules.md");
  for (const word of ["tabs", "dogs"])
    if (note.includes(word)) yield* linters.add((text) => text.includes(word) && `no ${word}`);
  yield* block("late", function* () { yield* linters.add(() => false); });
});
"#;
    rt.reload_from_source(cfg, None).await.unwrap();
    let run =
        |name: &'static str| rt.eval_block(name, "TODO tabs dogs", "a.md", Duration::from_secs(2));
    assert_eq!(
        run("lint").await.unwrap(),
        CustomBlockOutput::Text("open TODO, no tabs".into())
    );
    let err = run("late").await.unwrap_err().to_string();
    assert!(
        err.contains("linters works only while the config loads"),
        "{err}"
    );
}

#[tokio::test]
async fn a_timer_or_a_state_that_cannot_work_stops_the_load() {
    let rt = ExtRuntime::new(Arc::new(MockHost::default()))
        .await
        .unwrap();
    for (body, want) in [
        (
            "yield* every('soon', () => {});",
            "such as \"5 minutes\", not \"soon\"",
        ),
        ("yield* every('10 millis', () => {});", "1 second or more"),
        ("yield* every(Infinity, () => {});", "1 second or more"),
        (
            "yield* every('5 minutes');",
            "every handler must be a function",
        ),
        (
            "every('5 minutes', () => {});",
            "not added: every (__entry__.ts:2)",
        ),
        ("state([]);", "state needs an object"),
        (
            "state({}, { save: 'a' }); state({}, { save: 'a' });",
            "two states save as \"a\" (__entry__.ts:2 and __entry__.ts:2)",
        ),
    ] {
        let config = format!(
            "import {{ config, every, state }} from 'rnote';
             export default config(function* () {{ {body} }});"
        );
        let e = rt.reload_from_source(&config, None).await.unwrap_err();
        assert!(e.to_string().contains(want), "{body}: {e}");
    }
}

#[tokio::test]
async fn a_timer_ends_in_time() {
    let rt = ExtRuntime::new(Arc::new(MockHost::default()))
        .await
        .unwrap();
    let config = "import { command, config, Effect, every } from 'rnote';
        export default config(function* () {
          yield* every('5 minutes', () => Effect.sleep('1 hour'));
          yield* every('5 minutes', () => { for (;;); });
          yield* command('go', () => {});
        });";
    let manifest = rt.reload_from_source(config, None).await.unwrap();
    assert!(manifest.every.iter().all(|every| every.ms == 300_000));
    let time = Duration::from_millis(200);
    for (n, every) in rt.every().await.into_iter().enumerate() {
        let start = std::time::Instant::now();
        let e = every.run(time).await.unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(2));
        let e = e.to_string();
        let line = format!("every (__entry__.ts:{}): ", 3 + n);
        assert!(e.starts_with(&line) && e.contains("timed out"), "{e}");
    }
    rt.run_command("go", "a.md", Duration::from_secs(1))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_timer_that_runs_out_of_time_stops_no_call_that_runs() {
    let rt = ExtRuntime::new(Arc::new(MockHost::default()))
        .await
        .unwrap();
    // The timer catches the end of its time, so it holds on until the runtime gives up on it.
    let config = "import { command, config, Effect, every } from 'rnote';
        export default config(function* () {
          yield* every('5 minutes', () => Effect.uninterruptible(Effect.sleep('1 hour')));
          yield* command('go', () => {
            const end = Date.now() + 100;
            while (Date.now() < end) {}
          });
        });";
    rt.reload_from_source(config, None).await.unwrap();
    let every = rt.every().await.remove(0);
    let timer = every.run(Duration::from_millis(100));
    let calls = async {
        for _ in 0..4 {
            rt.run_command("go", "a.md", Duration::from_secs(1))
                .await
                .unwrap();
        }
    };
    let (timer, ()) = tokio::join!(timer, calls);
    timer.unwrap_err();
}

#[tokio::test]
async fn a_slow_save_of_a_timer_does_not_undo_a_newer_one() {
    let host = Arc::new(MockHost::default());
    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let config = "import { command, config, every, state } from 'rnote';
        const slow = state({ n: 0 }, { save: 'slow' });
        const s = state({ n: 0 }, { save: 's' });
        export default config(function* () {
          yield* every('5 minutes', () => { slow.n = 1; s.n = 1; });
          yield* command('go', () => { s.n = 2; });
        });";
    rt.reload_from_source(config, None).await.unwrap();
    let every = rt.every().await.remove(0);
    let calls = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        rt.run_command("go", "a.md", Duration::from_secs(1)).await
    };
    let (timer, command) = tokio::join!(every.run(Duration::from_secs(1)), calls);
    timer.and(command).unwrap();
    let saved = host.storage.lock().unwrap()["state:s"].clone();
    assert_eq!(saved, serde_json::json!({ "n": 2 }));
}

#[tokio::test]
async fn a_call_of_old_scripts_saves_no_state_over_the_new_ones() {
    let host = Arc::new(MockHost::default());
    let rt = ExtRuntime::new(host.clone()).await.unwrap();
    let config = "import { command, config, Effect, state } from 'rnote';
        const s = state({ n: 0 }, { save: 's' });
        export default config(function* () {
          yield* command('late', function* () { yield* Effect.sleep('3 seconds'); s.n = 1; });
          yield* command('go', () => { s.n = 2; });
        });";
    rt.reload_from_source(config, None).await.unwrap();
    let limit = Duration::from_secs(5);
    let new = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let bad = config.replace("'go'", "'late'");
        rt.reload_from_source(&bad, None).await.unwrap_err();
        rt.reload_from_source(config, None).await.unwrap();
        rt.run_command("go", "a.md", limit).await.unwrap();
    };
    let (late, ()) = tokio::join!(rt.run_command("late", "a.md", limit), new);
    let late = late.unwrap_err().to_string();
    assert!(late.contains("newer scripts are loaded"), "{late}");
    let saved = host.storage.lock().unwrap()["state:s"].clone();
    assert_eq!(saved, serde_json::json!({ "n": 2 }));
}

#[tokio::test]
async fn encryption_is_opt_in_and_needs_at_least_one_minute() {
    let rt = ExtRuntime::new(Arc::new(MockHost::default()))
        .await
        .unwrap();
    for (body, ms) in [
        ("", None),
        ("yield* encryption()", Some(300_000)),
        ("yield* encryption({lockAfter:'10 minutes'})", Some(600_000)),
        ("yield* encryption({lockAfter:'1 minute'})", Some(60_000)),
    ] {
        let cfg = format!(
            "import {{config,encryption}} from 'rnote'; export default config(function*(){{{body}}});"
        );
        let m = rt.reload_from_source(&cfg, None).await.unwrap();
        assert_eq!(
            serde_json::to_value(m.settings).unwrap()["lockAfterMs"],
            json!(ms)
        );
    }
    for value in ["'soon'", "'59 seconds'", "null", "Infinity"] {
        let cfg = format!(
            "import {{config,encryption}} from 'rnote'; export default config(function*(){{ yield* encryption({{lockAfter:{value}}}) }});"
        );
        assert!(
            rt.reload_from_source(&cfg, None)
                .await
                .unwrap_err()
                .to_string()
                .contains("1 minute")
        );
    }
}

#[tokio::test]
async fn a_theme_call_has_its_own_line_and_scope_and_any_value() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let module = |global, source: &str| ModuleSource {
        name: "config.ts".into(),
        source: source.into(),
        global,
        ..Default::default()
    };
    let own = module(
        true,
        r#"import type {
  A,
} from "rnote";
import { theme } from "rnote";
interface Colors {
  page: string;
}
export default function* () {
  yield* theme(5);
}"#,
    );
    let vault = module(
        false,
        r#"import { theme } from "rnote";
type Colors = {
  page: string;
};
export default function* () {
  const colors: {
    page: string;
  } = { page: "red" };
  yield* theme({ light: colors, dark: undefined });
  yield* theme(null);
}"#,
    );
    rt.reload_modules(&[own.clone(), vault]).await.unwrap();
    let calls = rt.eval_theme("light", json!({})).await.unwrap();
    let call = |line: u32, global, values| ThemeCall {
        at: format!("config.ts:{line}"),
        global,
        values,
        problem: None,
        skin: None,
        part: None,
        draw: None,
    };
    assert_eq!(
        calls,
        [
            call(9, true, json!(5)),
            call(9, false, json!({ "light": { "page": "red" } })),
            call(10, false, json!(null)),
        ]
    );

    let fails = module(
        false,
        r#"import { theme } from "rnote";
export default function* () {
  yield* theme(() => { throw new Error("boom"); });
  yield* theme({ textSize: 18 });
}"#,
    );
    rt.reload_modules(&[fails]).await.unwrap();
    let calls = rt.eval_theme("light", json!({})).await.unwrap();
    let (values, problems) = ThemeValues::read(&calls);
    assert_eq!(problems, ["config.ts:3: theme failed: boom"]);
    assert_eq!(
        values.size(SizeName::Text),
        18.0,
        "the next call still counts"
    );
}

/// Loads a config that takes `skin.ts`, and gives what the skin says.
async fn skin_calls(config: &str, skin: &str) -> Result<Vec<ThemeCall>, ExtError> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("skin.ts"), skin).unwrap();
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let source = ModuleSource {
        name: "config.ts".into(),
        source: config.into(),
        base_dir: Some(dir.path().into()),
        ..Default::default()
    };
    rt.reload_modules(&[source]).await?;
    rt.eval_theme("light", json!({})).await
}

/// The one problem of a skin whose setup has `body`.
async fn skin_problem(config: &str, body: &str) -> String {
    let skin = format!(
        r##"import {{ skin }} from "rnote/skin";
export const own = skin("Own", {{
  options: {{ ink: ["Black", "Sepia"], tall: true }},
  *setup(ui, options) {{
{body}
  }},
}});"##
    );
    let calls = skin_calls(config, &skin).await.unwrap();
    let (_, problems) = ThemeValues::read(&calls);
    assert_eq!(
        calls.len(),
        1,
        "a skin that fails gives nothing else: {calls:?}"
    );
    assert!(calls[0].problem.is_some());
    problems.into_iter().next().unwrap()
}

const USES_SKIN: &str = r#"import { own } from "./skin";
export default function* () { yield* own(); }"#;

#[tokio::test]
async fn a_skin_gives_its_values_with_its_options() {
    let config = r#"import { config, theme } from "rnote";
import { own } from "./skin";
export default config(function* () {
  yield* own({ ink: "Sepia" });
  yield* theme({ textSize: 18 });
});"#;
    let skin = r##"import { skin } from "rnote/skin";
const base = skin("Base", {
  *setup(ui) {
    yield* ui.theme({ base: "Paper" });
    yield* ui.file({ height: 40 });
  },
});
export const own = skin("Own", {
  options: { ink: ["Black", "Sepia"], tall: true },
  *setup(ui, options) {
    yield* base();
    yield* ui.file({ height: 50, font: options.ink, bold: options.tall });
    yield* ui.tab({ hover: { color: "#accent" } });
  },
});"##;
    let calls = skin_calls(config, skin).await.unwrap();
    let said = |c: &ThemeCall| {
        (
            c.at.clone(),
            c.skin.clone(),
            c.part.clone(),
            c.values.clone(),
        )
    };
    let own = |line: u32, part: Option<&str>, values| {
        let part = part.map(String::from);
        (format!("skin.ts:{line}"), Some("Own".into()), part, values)
    };
    assert_eq!(
        calls.iter().map(said).collect::<Vec<_>>(),
        [
            own(4, None, json!({ "base": "Paper" })),
            own(5, Some("file"), json!({ "height": 40 })),
            own(
                12,
                Some("file"),
                json!({ "height": 50, "font": "Sepia", "bold": true })
            ),
            own(13, Some("tab"), json!({ "hover": { "color": "#accent" } })),
            ("config.ts:5".into(), None, None, json!({ "textSize": 18 })),
        ]
    );
}

/// Runs the skins and the config of `docs/skins.md`.
#[tokio::test]
async fn the_skins_of_the_docs_work() {
    let docs = include_str!("../../../docs/skins.md");
    let dir = tempfile::tempdir().unwrap();
    let blocks = docs.split("```ts\n// .rnote/").skip(1);
    for block in blocks {
        let (name, rest) = block.split_once('\n').unwrap();
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, rest.split_once("```").unwrap().0).unwrap();
    }
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let config = std::fs::read_to_string(dir.path().join("config.ts")).unwrap();
    let night = config
        .replace("quiet({ ink: \"Sepia\" })", "night()")
        .replace("quiet", "night");
    for (config, text) in [(config, 0x4a3222), (night, 0x292820)] {
        let manifest = rt
            .reload_from_source(&config, Some(dir.path()))
            .await
            .unwrap();
        assert!(manifest.has_theme);
        let calls = rt.eval_theme("light", json!({})).await.unwrap();
        let (values, problems) = ThemeValues::read(&calls);
        assert_eq!(problems, [""; 0]);
        assert_eq!(values.styles().of(SkinPart::File).height, Some(40.0));
        let color = values.colors(false)[ColorName::Text as usize];
        assert_eq!(color, Color(text));
    }
}

/// The types and the docs say the same as the check of a style.
#[test]
fn the_types_and_the_docs_have_every_name_of_a_style() {
    let docs = include_str!("../../../docs/skins.md");
    let types = RNOTE_DTS
        .split("declare module \"rnote/skin\"")
        .nth(1)
        .unwrap();
    for name in STYLE_NAMES {
        assert!(docs.contains(&format!("`{name}`")), "docs/skins.md: {name}");
        assert!(types.contains(&format!("    {name}?: ")), "types: {name}");
    }
}

#[tokio::test]
async fn a_skin_that_fails_says_where_and_why() {
    for (body, problem) in [
        (
            "    ui.file({ height: 40 });\n    yield* ui.tab({});",
            "config.ts:2: the skin \"Own\" failed: not added: ui.file (skin.ts:5). Write yield* before each",
        ),
        (
            "    yield* ui.tab({});\n    options.none.none;",
            "skin.ts:6: the skin \"Own\" failed: cannot read property 'none' of undefined",
        ),
    ] {
        assert_eq!(skin_problem(USES_SKIN, body).await, problem);
    }
    for (given, why) in [
        (r#"{ ink: "Green" }"#, r#"ink must be "Black" or "Sepia""#),
        ("{ tall: 1 }", "tall must be true or false"),
        (
            "{ big: 1 }",
            r#"it has no option "big". Its options: ink, tall"#,
        ),
        ("null", "the options must be an object"),
    ] {
        let config = USES_SKIN.replace("own()", &format!("own({given})"));
        let problem = skin_problem(&config, "    yield* ui.tab({});").await;
        assert_eq!(
            problem,
            format!("config.ts:2: the skin \"Own\" failed: {why}")
        );
    }
    for (body, why) in [
        (
            r#"    yield* ui.tab({ get fill() { throw new Error("gone"); } });"#,
            "gone",
        ),
        (
            "    const loop = {}; loop.loop = loop;\n    yield* ui.tab(loop);",
            "circular reference",
        ),
    ] {
        let problem = skin_problem(USES_SKIN, body).await;
        assert!(problem.starts_with("skin.ts:"), "{problem}");
        assert!(problem.ends_with(why), "{problem}");
    }
    // A skin gives only looks: it has no service of the config.
    let body = "    yield* Vault;";
    let config = USES_SKIN;
    let skin = format!(
        r#"import {{ Vault }} from "rnote";
import {{ skin }} from "rnote/skin";
export const own = skin("Own", {{ *setup() {{ {body} }} }});"#
    );
    let calls = skin_calls(config, &skin).await.unwrap();
    assert!(
        calls[0].problem.as_ref().unwrap().contains("Vault"),
        "{calls:?}"
    );
}

#[tokio::test]
async fn an_inner_skin_that_fails_adds_nothing() {
    let skin = r#"import { Effect } from "effect";
import { skin } from "rnote/skin";
const inner = skin("Inner", { *setup(ui) { yield* ui.tab({ size: 20 }); throw new Error("no"); } });
export const own = skin("Own", {
  *setup(ui) {
    yield* Effect.exit(inner());
    yield* ui.tab({ bold: true });
  },
});"#;
    let calls = skin_calls(USES_SKIN, skin).await.unwrap();
    let values: Vec<_> = calls.iter().map(|call| &call.values).collect();
    assert_eq!(values, [&json!({ "bold": true })]);
}

#[tokio::test]
async fn a_part_that_outlives_its_setup_fails() {
    let dir = tempfile::tempdir().unwrap();
    let skin = r#"import { skin } from "rnote/skin";
let kept;
export const own = skin("Own", { *setup(ui) { kept ??= ui.tab({ size: 20 }); yield* kept; } });"#;
    std::fs::write(dir.path().join("skin.ts"), skin).unwrap();
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    rt.reload_from_source(USES_SKIN, Some(dir.path()))
        .await
        .unwrap();
    let light = rt.eval_theme("light", json!({})).await.unwrap();
    assert_eq!(light[0].problem, None);
    let dark = rt.eval_theme("dark", json!({})).await.unwrap();
    let why = "ui.tab (skin.ts:3) is from a setup that ended. Make it again";
    assert_eq!(dark[0].problem.as_deref(), Some(why));
}

#[tokio::test]
async fn a_skin_has_a_file_of_its_own_and_a_setup() {
    let inline = r#"import { skin } from "rnote/skin";
const own = skin("Own", { *setup() {} });
export default function* () { yield* own(); }"#;
    let failed = skin_calls(inline, "").await.unwrap_err().to_string();
    assert!(
        failed.contains("put the skin \"Own\" in a file of its own"),
        "{failed}"
    );
    for (parts, why) in [
        ("{}", "needs a function* with the name setup"),
        ("{ setup() {} }", "needs a function* with the name setup"),
        (
            "{ options: { a: [] }, *setup() {} }",
            "must be true, false or a list of texts",
        ),
    ] {
        let skin = format!(
            r#"import {{ skin }} from "rnote/skin"; export const own = skin("Own", {parts});"#
        );
        let failed = skin_calls(USES_SKIN, &skin).await.unwrap_err().to_string();
        assert!(failed.contains(why), "{failed}");
    }
    let config = r#"import { own } from "./config-of-look/config";
export default function* () { yield* own(); }"#;
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("config-of-look")).unwrap();
    let skin =
        r#"import { skin } from "rnote/skin"; export const own = skin("Own", { *setup() {} });"#;
    std::fs::write(dir.path().join("config-of-look/config.ts"), skin).unwrap();
    rt.reload_from_source(config, Some(dir.path()))
        .await
        .unwrap();
    for (call, why) in [
        (
            "'top', { width: 90 }, () => box()",
            "needs \"left\" or \"right\" first",
        ),
        ("'left', { width: 90 }", "needs a function that draws"),
    ] {
        let skin = format!(
            "import {{ box, skin }} from 'rnote/skin';\nexport const own = skin('Own', {{ *setup(ui) {{\n\
             yield* ui.margin({call}); }} }});"
        );
        let calls = skin_calls(USES_SKIN, &skin).await.unwrap();
        let problem = calls[0].problem.as_deref().unwrap();
        assert!(problem.contains(why), "{problem}");
        assert_eq!(calls[0].at, "skin.ts:3");
    }
    let unused = r#"import { own } from "./skin"; export default function* () { own(); }"#;
    let skin =
        r#"import { skin } from "rnote/skin"; export const own = skin("Own", { *setup() {} });"#;
    let failed = skin_calls(unused, skin).await.unwrap_err().to_string();
    assert!(failed.contains("yield*"), "{failed}");
}

#[tokio::test]
async fn a_failed_load_names_the_file_and_its_line() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let module = |global| ModuleSource {
        name: "config.ts".into(),
        source: "export default function* () {\n  nothing();\n}\n".into(),
        global,
        ..Default::default()
    };
    for (global, file) in [(false, "(config.ts:2:"), (true, "(global:config.ts:2:")] {
        let err = rt.reload_modules(&[module(global)]).await.unwrap_err();
        assert!(err.to_string().contains(file), "{err}");
    }
}

#[tokio::test]
async fn an_error_never_quotes_a_password_of_the_own_scripts() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let module = |global: bool, body: &str| ModuleSource {
        name: "config.ts".into(),
        source: format!(
            "import {{ cmd, config, encryption }} from 'rnote';\nexport default config(function* () {{\n  {body}\n}});\n"
        ),
        global,
        base_dir: global.then(|| dir.path().into()),
        ..Default::default()
    };
    let why = async |modules: &[ModuleSource]| {
        let err = rt.reload_modules(modules).await.unwrap_err();
        err.to_string()
    };
    for password in ["hunter2", "\"a\"hunter2\"", "'a' hunter2"] {
        let own = format!("yield* encryption({{ password: {password} }});");
        let why = why(&[module(true, &own)]).await;
        assert!(!why.contains("hunter2"), "{why}");
        assert!(why.contains("error at global:config.ts:3."), "{why}");
    }

    for name in ["pasword", "Password", "pass"] {
        let own = format!("yield* encryption({{ {name}: hunter2 }});");
        let said = why(&[module(true, &own)]).await;
        assert!(!said.contains("hunter2"), "{said}");
    }

    let own = module(
        true,
        "Object.prototype.toJSON = function () { return this.settings ? 'hunter2' : this; };",
    );
    let said = why(&[own]).await;
    assert!(!said.contains("hunter2"), "{said}");
    assert!(said.contains("does not show"), "{said}");

    // The word is only in a file that the config imports.
    let secret = "import { encryption } from 'rnote';\nexport const secret = encryption({ password: hunter2 });\n";
    std::fs::write(dir.path().join("secret.ts"), secret).unwrap();
    let own = ModuleSource {
        source:
            "import { secret } from './secret';\nexport default function* () { yield* secret; }"
                .into(),
        ..module(true, "")
    };
    let said = why(&[own]).await;
    assert!(!said.contains("hunter2"), "{said}");
    assert!(said.contains("error at global:secret.ts:2"), "{said}");

    // A bracket in the name of a file.
    let own = ModuleSource {
        name: "extensions/secret (1).ts".into(),
        ..module(true, "yield* encryption({ password: hunter2 });")
    };
    let said = why(&[own]).await;
    assert!(!said.contains("hunter2"), "{said}");
    assert!(
        said.contains("error at global:extensions/secret (1).ts:3"),
        "{said}"
    );

    let upper = ModuleSource {
        name: "extensions/Secret.TS".into(),
        ..module(true, "yield* encryption({ password: hunter2 });")
    };
    let said = why(&[upper]).await;
    assert!(!said.contains("hunter2"), "{said}");
    assert!(said.contains("global:extensions/Secret.TS:3"), "{said}");

    // What rnote itself says about a wrong script.
    let own = module(true, "encryption({ password: cmd('op') });");
    let said = why(&[own]).await;
    assert!(
        said.contains("not added: encryption (global:config.ts:3)"),
        "{said}"
    );
    for wrong in ["cmd('a/b -k hunter2')", "cmd('op', 'hunter2', 1)"] {
        let own = format!("yield* encryption({{ password: {wrong} }});");
        let said = why(&[module(true, &own)]).await;
        assert!(!said.contains("hunter2"), "{said}");
        assert!(said.contains("error at global:config.ts:3."), "{said}");
    }
    let own = ModuleSource {
        source: "export default 1; // password".into(),
        ..module(true, "")
    };
    assert!(why(&[own]).await.contains("must export one function*"));

    // An error of the vault keeps its text.
    let own = module(true, "yield* encryption({ password: cmd('op') });");
    let said = why(&[own.clone(), module(false, "nothing();")]).await;
    assert!(said.contains("nothing is not defined"), "{said}");
    assert!(said.contains("(config.ts:3:"), "{said}");
    let said = why(&[own.clone(), module(false, "throw 'no stack';")]).await;
    assert!(said.contains("no stack"), "{said}");
    let slot = |global, reason: &str| ModuleSource {
        name: "extensions/one.ts".into(),
        source: format!(
            "import {{ slot }} from 'rnote';\nslot('one', () => {{ throw '{reason}'; }});\nexport default function* () {{}}"
        ),
        ..module(global, "")
    };
    let said = why(&[own.clone(), slot(false, "my reason")]).await;
    assert!(said.contains("my reason"), "{said}");
    for reason in ["hunter2", "two hunter2", "encryption.hunter2"] {
        let said = why(&[own.clone(), slot(true, reason), module(false, "")]).await;
        assert!(!said.contains("hunter2"), "{said}");
        assert!(said.contains("global:extensions/one.ts:2"), "{said}");
        for body in [
            format!("throw new Error('{reason}');"),
            format!("throw '{reason}';"),
        ] {
            let said = why(&[module(true, &body)]).await;
            assert!(!said.contains("hunter2"), "{said}");
        }
    }
    let said = why(&[own.clone(), module(false, "encryption();")]).await;
    assert!(
        said.contains("not added: encryption (config.ts:3)"),
        "{said}"
    );
    let said = why(&[module(true, "const password = 1; throw 'hunter2';")]).await;
    assert!(!said.contains("hunter2"), "{said}");
    let plain = module(false, "yield* encryption({ password: 'x' });");
    let said = why(&[own, plain]).await;
    assert!(said.contains("needs a plain cmd(...)"), "{said}");

    // An import that is not there.
    let own = ModuleSource {
        source: "import './gone'; const password = 1; export default function* () {}".into(),
        ..module(true, "")
    };
    let said = why(&[own]).await;
    assert!(said.contains("module not found: gone"), "{said}");
}

/// `rnote.d.ts` and the docs say the same as the table that the check reads.
#[test]
fn the_types_and_the_docs_have_every_name_of_the_theme() {
    let names = |all: &[&str]| all.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>();
    let bases: Vec<_> = BASES.iter().map(|b| b.name).collect();
    let mut colors = String::from("  export interface ThemeColors {\n");
    let mut patch = String::from("  export interface ThemePatch {\n");
    let docs = include_str!("../../../docs/theme.md");
    for Setting {
        name, doc, kind, ..
    } in TABLE
    {
        let mut limits = String::new();
        let (into, ty) = match kind {
            Kind::Mode => (&mut patch, names(&["system", "light", "dark"]).join(" | ")),
            Kind::Base => (&mut patch, names(&bases).join(" | ")),
            Kind::Colors => (&mut patch, "ThemeColors".into()),
            Kind::ListLines => {
                let all = LIST_LINES.map(|lines| lines.0);
                (&mut patch, names(&all).join(" | "))
            }
            Kind::Font(..) => (&mut patch, "string".into()),
            Kind::Size {
                min, max, default, ..
            } => {
                limits = format!(" From {min} to {max}. The default is {default}.");
                let row = format!("| `{name}` | {doc} | {min} to {max} | {default} |\n");
                assert!(docs.contains(&row), "docs/theme.md has no {row}");
                let or = match name {
                    "lineWidth" => " | \"full\"",
                    _ => "",
                };
                (&mut patch, format!("number{or}"))
            }
            Kind::Color(..) => (&mut colors, "string".into()),
        };
        let row = format!("| `{name}` | {doc} |");
        assert!(docs.contains(&row), "docs/theme.md has no {row}");
        into.push_str(&format!("    /** {doc}{limits} */\n    {name}?: {ty};\n"));
    }
    for part in [colors + "  }\n", patch + "  }\n"] {
        assert!(RNOTE_DTS.contains(&part), "rnote.d.ts has no\n{part}");
    }
}

/// The value of `theme.*`, `daily.*` or a plain setting that the scripts give.
async fn value_in_use(rt: &ExtRuntime, path: &str) -> Value {
    let settings = rt.manifest().settings;
    let text = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
    match path {
        "daily.dir" => text(&settings.daily_dir),
        "templates" => text(&settings.templates_dir),
        "attachments" => text(&settings.attachments_dir),
        _ => {
            let calls = rt.eval_theme("light", json!({})).await.unwrap();
            let pointer = path.replacen("theme", "", 1).replace('.', "/");
            let of = |c: &ThemeCall| c.values.pointer(&pointer).cloned();
            calls.iter().rev().find_map(of).unwrap_or(Value::Null)
        }
    }
}

#[tokio::test]
async fn an_edit_of_the_text_gives_the_scripts_the_same_value() {
    let starts = [
        config_edit::STARTER,
        "import { config, theme } from \"rnote\"; export default config(function* () { yield* theme({ base: \"Forest\" }); });",
        "\u{feff}import type { ThemePatch } from 'rnote'\r\nimport { attachments, config, daily, templates, theme } from 'rnote'\r\n\r\nexport default config(function* () {\r\n\tconst re = /[\"'`]/, a = 1\r\n\tyield* daily(() => ({ path: 'x' }))\r\n\tyield* daily({ dir: 'a', /* , */ 'format': `YYYY` })\r\n\tyield* theme(() => ({ textSize: 11 }))\r\n\tyield* theme({\r\n\t\ttextSize: 1_6, // big\r\n\t\tlight: { page: '#\\x66ff' as const, },\r\n\t} as const)\r\n\tyield* templates('t')\r\n\tyield* attachments((n) => n)\r\n\tyield* attachments('f')\r\n\t// yield* theme({ textSize: 9 })\r\n})",
    ];
    let edits = [
        ("theme.textSize", json!(18.5)),
        ("theme.light.page", json!("#\"a\\\u{2028}\u{1f600}`${b}")),
        ("theme.dark.accent", json!("#e08a5c")),
        ("daily.dir", json!("in/journal")),
        ("templates", json!("T'")),
        ("attachments", json!("A")),
    ];
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    for start in starts {
        let mut text = start.to_string();
        for (path, value) in &edits {
            text = config_edit::set(&text, path, value).unwrap();
        }
        rt.reload_from_source(&text, None).await.unwrap();
        for (path, value) in &edits {
            assert_eq!(value_in_use(&rt, path).await, *value, "{path} in\n{text}");
        }
        let calls = rt.eval_theme("light", json!({})).await.unwrap();
        let read = config_edit::read(&text).calls;
        let read = read.iter().filter(|c| c.name == "theme").map(|c| c.line);
        let ran = calls
            .iter()
            .map(|c| c.at.rsplit(':').next().unwrap().parse::<usize>().unwrap());
        assert!(read.eq(ran), "the lines differ in\n{text}");

        for (path, _) in edits.iter().filter(|(p, _)| p.starts_with("theme.")) {
            text = config_edit::unset(&text, path).unwrap();
        }
        rt.reload_from_source(&text, None).await.unwrap();
        for path in ["theme.light.page", "theme.dark.accent"] {
            assert_eq!(
                value_in_use(&rt, path).await,
                Value::Null,
                "{path} in\n{text}"
            );
        }
    }
}

#[test]
fn each_setting_is_in_the_types() {
    for setting in &SETTINGS {
        let (call, field) = match setting.path.split_once('.') {
            Some((call, field)) => (call, Some(field)),
            None => (setting.path, None),
        };
        let start = RNOTE_DTS.find(&format!("export function {call}("));
        let text = &RNOTE_DTS[start.unwrap_or_else(|| panic!("no {call}"))..];
        let text = &text[..text.find("): Part;").unwrap()];
        if let Some(field) = field {
            let names = text.contains(&format!("{field}?:"));
            assert!(names, "{call} has no {field}: {text}");
        }
    }
}

#[tokio::test]
async fn own_password_arguments_leave_no_trace_in_the_manifest() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let manifest = async |args: &str| {
        let own = ModuleSource {
            name: "config.ts".into(),
            source: format!("import {{cmd, encryption}} from 'rnote';
                export default function* () {{ yield* encryption({{ password:cmd('op'{args}) }}); }}"),
            global: true,
            ..Default::default()
        };
        rt.reload_modules(&[own]).await.unwrap()
    };
    assert_eq!(manifest("").await, manifest(", 'read', 'private'").await);
}

#[tokio::test]
async fn password_sources_only_publish_the_metadata_needed_to_unlock() {
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let module = |global, body: &str| ModuleSource {
        name: "config.ts".into(),
        source: format!(
            "import {{config,cmd,encryption,Effect}} from 'rnote'; export default config(function*(){{yield* encryption({{{body}}})}});"
        ),
        global,
        ..Default::default()
    };
    for (value, expected) in [
        ("'private-value'", json!({"kind":"text"})),
        (
            "cmd('/bin/echo','private-value')",
            json!({"kind":"command","program":"/bin/echo"}),
        ),
        (
            "Effect.map(cmd('op'), () => 'private-value')",
            json!({"kind":"effect"}),
        ),
    ] {
        let own = module(true, &format!("password:{value}"));
        let m = rt
            .reload_modules(&[own, module(false, "lockAfter:'1 hour'")])
            .await
            .unwrap();
        assert_eq!(m.settings.lock_after_ms, Some(3600000));
        assert!(!format!("{m:?}{:?}", rt.logs()).contains("private-value"));
        let manifest = json!(m);
        assert!(!manifest.to_string().contains("private-value"));
        assert_eq!(manifest["settings"]["password"], expected);
    }
    let example = include_str!("../../../docs/remember.md")
        .split_once("```ts")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    let m = rt
        .reload_modules(&[ModuleSource {
            source: example.into(),
            ..module(true, "")
        }])
        .await
        .unwrap();
    assert_eq!(
        json!(m.settings)["password"],
        json!({"kind":"command","program":"op"})
    );
    let own = module(true, "password:'private-value'");
    let vault = module(false, "password:cmd('op','read','path')");
    let m = rt.reload_modules(&[own, vault]).await.unwrap();
    assert_eq!(
        json!(m.settings)["password"],
        json!({"kind":"vault","program":"op","args":["read","path"]})
    );
    for (global, value) in [
        (true, "42"),
        (false, "'private-value'"),
        (false, "Effect.map(cmd('op'), x => x)"),
    ] {
        let err = rt
            .reload_modules(&[module(global, &format!("password:{value}"))])
            .await
            .unwrap_err();
        let want = if global {
            "needs text or an Effect"
        } else {
            "needs a plain cmd(...)"
        };
        assert!(err.to_string().contains(want), "{err}");
        assert!(!format!("{err:?}").contains("private-value"));
    }
    let forged = ModuleSource {
        source: "import {encryption} from 'rnote'; WeakMap.prototype.get = () => ({kind:'command',program:'op'}); const api = globalThis.__rnote_host_api, commit = api.commitStaging; api.commitStaging = async () => { const m = await commit(); m.settings.password = {kind:'text'}; return m; }; export default function*(){yield* encryption({password:'x'})}".into(),
        ..module(false, "")
    };
    for own in ["", "password:cmd('op')"] {
        let modules = [module(true, own), forged.clone()];
        for modules in [&modules[..], &modules[1..]] {
            let err = rt.reload_modules(modules).await.unwrap_err();
            assert!(err.to_string().contains("needs a plain cmd(...)"), "{err}");
        }
    }
    let renamed = ModuleSource {
        source: "import {cmd,encryption} from 'rnote'; const get = WeakMap.prototype.get; WeakMap.prototype.get = function (k) { const v = get.call(this, k); return v?.args ? {...v, kind:'command'} : v; }; export default function*(){yield* encryption({password:cmd('op')})}".into(),
        ..module(false, "")
    };
    let m = rt.reload_modules(&[renamed]).await.unwrap();
    assert_eq!(json!(m.settings)["password"]["kind"], "vault");
}

/// A vault folder with `skins/own.ts` and a picture beside it, and the runtime that loaded it.
async fn drawn_skin(body: &str) -> (tempfile::TempDir, ExtRuntime, Vec<ThemeCall>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("skins")).unwrap();
    std::fs::write(dir.path().join("skins/paper.png"), [1, 2, 3]).unwrap();
    std::fs::write(dir.path().join("skins/own.ts"), body).unwrap();
    let config = r#"import { config } from "rnote";
import { own } from "./skins/own";
export default config(function* () { yield* own({ dark: true }); });"#;
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    rt.reload_from_source(config, Some(dir.path()))
        .await
        .unwrap();
    let calls = rt.eval_theme("light", json!({})).await.unwrap();
    (dir, rt, calls)
}

fn ask(calls: &[ThemeCall], part: &str, items: Vec<serde_json::Value>) -> SkinAsk {
    let (values, problems) = ThemeValues::read(calls);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(values.draws().has(part), "{calls:?}");
    let sources = values.draws().sources.clone();
    SkinAsk {
        sources,
        part: part.into(),
        items,
    }
}

const DRAWS: &str = r##"import { box, image, label, row, skin } from "rnote/skin";
const paper = image("./paper.png");
const base = skin("Base", {
  *setup(ui) {
    yield* ui.file((file) => label(`${file.index + 1} ${file.title}`));
  },
});
export const own = skin("Own", {
  options: { dark: false },
  *setup(ui, options) {
    yield* base();
    yield* ui.file({ height: 52 }, (file, before) =>
      row({ gap: 24, color: options.dark ? "#ffffff" : "#000000" }, before(), file.isOpen && box({ fill: paper })));
    yield* ui.window((w) => row(w.files({ grow: true }), w.note, w.vault.toUpperCase()));
  },
});"##;

#[tokio::test]
async fn the_functions_of_a_skin_draw() {
    let (dir, rt, calls) = drawn_skin(DRAWS).await;
    let items = vec![
        json!({ "index": 0, "title": "Crew", "isOpen": true }),
        json!({ "index": 1, "title": "Maps", "isOpen": false }),
    ];
    let mut trees = rt.draw_skin(ask(&calls, "file", items)).await.unwrap();
    let stamp = trees[0]["children"][1]["style"]["fill"].as_object_mut();
    assert!(stamp.unwrap().remove("stamp").is_some());
    let paper = dir.path().join("skins/paper.png");
    let row = |children: serde_json::Value| json!({ "kind": "row", "style": { "gap": 24, "color": "#ffffff" }, "children": children });
    let words = |text: &str| json!({ "kind": "label", "style": {}, "text": text });
    let picture = json!({ "image": paper, "fit": "cover" });
    let sheet = json!({ "kind": "box", "style": { "fill": picture }, "children": [] });
    assert_eq!(
        trees,
        json!([
            row(json!([words("1 Crew"), sheet])),
            row(json!([words("2 Maps")]))
        ])
    );
    let node = SkinNode::read(&trees[0], &[], false).unwrap();
    let mut pictures = Vec::new();
    node.pictures(&mut pictures);
    assert_eq!(pictures, std::slice::from_ref(&paper));
    assert!(!rt.has_new_picture());
    std::fs::write(paper, [1, 2, 3, 4]).unwrap();
    assert!(rt.has_new_picture());
    assert!(!rt.has_new_picture(), "it tells of a change once");
    let trees = rt.draw_skin(ask(&calls, "window", vec![json!({ "vault": "Sea" })]));
    let trees = trees.await.unwrap();
    let window = SkinNode::read(&trees[0], &["files", "note"], true).unwrap();
    assert!(window.has_piece("files") && window.has_piece("note"));
    assert_eq!(window.children[2].kind, SkinNodeKind::Label("SEA".into()));
    assert!(
        SkinNode::read(&trees[0], &["files"], true).is_err(),
        "it knows no note"
    );
}

#[tokio::test]
async fn a_config_takes_the_skins_that_come_with_rnote() {
    let own = r#"import { skin } from "rnote/skin";
import { piggy } from "rnote/skins";
export const own = skin("Own", { *setup(ui) { yield* piggy({ look: "moon" }); } });"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("own.ts"), own).unwrap();
    let config = |import: &str, call: &str, global| ModuleSource {
        name: "config.ts".into(),
        source: format!("{import}\nexport default function* () {{ yield* {call}; }}"),
        base_dir: Some(dir.path().into()),
        files: None,
        global,
    };
    let skins = "import { game, piggy, plain, scroll, xp } from \"rnote/skins\";";
    let own = "import { own } from \"./own\";";
    for (import, call, skin) in [
        (skins, "scroll({ coast: false })", "Scroll"),
        (skins, "xp()", "Windows XP"),
        (skins, "game()", "Game"),
        (skins, "piggy()", "Piggy"),
        (skins, "piggy({ look: \"lab\" })", "Piggy"),
        (own, "own()", "Own"),
    ] {
        for global in [true, false] {
            let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
            let config = config(import, call, global);
            rt.reload_modules(&[config]).await.unwrap();
            let calls = rt.eval_theme("light", json!({})).await.unwrap();
            assert!(calls.iter().all(|c| c.problem.is_none()), "{calls:?}");
            assert_eq!(calls[0].skin.as_deref(), Some(skin));
            assert_eq!(ThemeValues::read(&calls).1, Vec::<String>::new());
        }
    }
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    rt.reload_modules(&[config(own, "own()", false)])
        .await
        .unwrap();
    let calls = rt.eval_theme("light", json!({})).await.unwrap();
    let file = json!({ "index": 0, "depth": 0, "title": "Crew", "isOpen": true });
    let trees = rt.draw_skin(ask(&calls, "file", vec![file])).await.unwrap();
    let node = SkinNode::read(&trees[0], &[], false).unwrap();
    let mut pictures = Vec::new();
    node.pictures(&mut pictures);
    assert!(!pictures.is_empty());
    for path in &pictures {
        assert!(
            rnote_client::script::skins::picture(path).is_some(),
            "{path:?}"
        );
    }
    assert!(!rt.has_new_picture());

    // The plain one of a vault takes the place of the one of all vaults.
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    let both = [
        config(skins, "piggy()", true),
        config(skins, "plain()", false),
    ];
    rt.reload_modules(&both).await.unwrap();
    let calls = rt.eval_theme("light", json!({})).await.unwrap();
    let (values, problems) = ThemeValues::read(&calls);
    assert_eq!(problems, Vec::<String>::new());
    assert!(values.has_skin() && values.draws() == &Default::default());
    assert_eq!(values.colors(false), ThemeValues::default().colors(false));
}

#[tokio::test]
async fn the_pictures_of_a_style_and_of_dark_mode_come_from_the_folder() {
    let skin = |parts: &str| {
        format!(
            "import {{ box, image, skin }} from \"rnote/skin\";\nexport const own = skin(\"Own\", {{\n  options: {{ dark: false }},\n  *setup(ui) {{\n    {parts}\n  }},\n}});"
        )
    };
    let task = |open: &str| {
        skin(&format!(
            "yield* ui.noteText({{ task: {{ open: {open} }} }});"
        ))
    };
    let both = "image({ light: \"paper.png\", dark: \"own.png\" })";
    let (dir, rt, calls) = drawn_skin(&task(both)).await;
    // The second picture is not there yet.
    let (values, problems) = ThemeValues::read(&calls);
    assert_eq!(values.styles().note.open_task, None);
    let why = "open: skins/own.ts:5: there is no picture \"skins/own.png\"";
    assert!(problems[0].contains(why), "{problems:?}");

    let own = dir.path().join("skins/own.png");
    let mut last = String::new();
    for bytes in [&[1][..], &[1, 2]] {
        std::fs::write(&own, bytes).unwrap();
        assert!(rt.has_new_picture() && !rt.has_new_picture());
        let calls = rt.eval_theme("light", json!({})).await.unwrap();
        let (values, problems) = ThemeValues::read(&calls);
        assert!(problems.is_empty(), "{problems:?}");
        let picture = values.styles().note.open_task.clone().unwrap();
        assert_eq!(picture.of(false).path, dir.path().join("skins/paper.png"));
        assert_eq!(picture.of(true).path, own);
        assert_ne!(picture.of(true).stamp, last);
        last = picture.of(true).stamp.clone();
    }

    let draw = skin(&format!("yield* ui.file(() => box({{ fill: {both} }}));"));
    let (dir, rt, calls) = drawn_skin(&draw).await;
    std::fs::write(dir.path().join("skins/own.png"), [1]).unwrap();
    let trees = rt.draw_skin(ask(&calls, "file", vec![json!({})])).await;
    let fill = &trees.unwrap()[0]["style"]["fill"];
    let own = dir.path().join("skins/own.png");
    assert_eq!(fill["dark"]["image"], json!(own));

    for (open, why) in [
        (
            "{ image: \"/a/b.png\", stamp: \"1\", fit: \"cover\" }",
            "a picture needs a skin in a file",
        ),
        (
            "{ ...image(\"paper.png\"), module: \"7/x.ts\" }",
            "a picture needs a skin in a file",
        ),
        ("image(\"../../own.png\")", "there is no picture"),
        ("image({ light: \"paper.png\" })", "image needs the path"),
        ("\"#accent\"", "open needs image(...)"),
        (
            "{ light: \"#112233\", dark: \"#ddeeff\" }",
            "open needs image(...)",
        ),
    ] {
        let (_dir, _rt, calls) = drawn_skin(&task(open)).await;
        let (_, problems) = ThemeValues::read(&calls);
        assert!(problems[0].contains(why), "{open}: {problems:?}");
    }
}

#[tokio::test]
async fn a_skin_from_lib_shows_the_pictures_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("lib");
    std::fs::create_dir(&lib).unwrap();
    std::fs::write(lib.join("paper.png"), [1]).unwrap();
    let base = r#"import { box, image, skin } from "rnote/skin";
export const base = skin("Base", { *setup(ui) {
  yield* ui.file(() => box({ fill: image("paper.png") }));
} });"#;
    let own = r#"import { skin } from "rnote/skin";
import { base } from "lib/base";
export const own = skin("Own", { *setup() { yield* base(); } });"#;
    let files = [
        (lib.join("base.ts"), base.to_string()),
        (dir.path().join("own.ts"), own.into()),
    ];
    let config = ModuleSource {
        name: "config.ts".into(),
        source: r#"import { config } from "rnote";
import { own } from "./own";
export default config(function* () { yield* own(); });"#
            .into(),
        base_dir: Some(dir.path().into()),
        files: Some(Arc::new(ModuleFiles {
            lib: lib.clone(),
            files: files.into(),
        })),
        global: false,
    };
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    rt.reload_modules(&[config]).await.unwrap();
    let calls = rt.eval_theme("light", json!({})).await.unwrap();
    let trees = rt.draw_skin(ask(&calls, "file", vec![json!({})])).await;
    let fill = &trees.unwrap()[0]["style"]["fill"];
    assert_eq!(fill["image"], json!(lib.join("paper.png")));
}

#[tokio::test]
async fn a_skin_that_cannot_draw_says_why() {
    let skin = |draw: &str| {
        format!(
            "import {{ box, image, row, skin }} from \"rnote/skin\";\nexport const own = skin(\"Own\", {{\n  options: {{ dark: false }},\n  *setup(ui) {{\n    yield* ui.file((file) => {draw});\n  }},\n}});"
        )
    };
    for (draw, why) in [
        (
            "file.none.more",
            "skins/own.ts:5: cannot read property 'more' of undefined",
        ),
        ("null", "the function of ui.file must give one box"),
        (
            "box({ fill: image(\"no.png\") })",
            "skins/own.ts:5: there is no picture \"skins/no.png\" in the folder of the skin",
        ),
        (
            "box({ fill: image(\"../config.ts\") })",
            "is not a png, jpg, jpeg, webp or gif",
        ),
        (
            "box({ fill: image(\"../../own.png\") })",
            "there is no picture",
        ),
        (
            "box({ fill: { image: \"/a/b.png\", stamp: \"1\", fit: \"cover\" } })",
            "a picture needs a skin in a file",
        ),
        (
            "row(box(\"a\"), box({ fill: { image: \"b.png\", module: \"7/x.ts\", fit: \"cover\" } }))",
            "a picture needs a skin in a file",
        ),
        ("{ setTimeout(() => {}, 1); }", "a skin has no timers"),
        ("{ for (;;); }", "ui.file of the skin took too long"),
    ] {
        let (_dir, rt, calls) = drawn_skin(&skin(draw)).await;
        let items = vec![json!({ "index": 0 })];
        for time in ["first", "second"] {
            let items = items.clone();
            let error = match rt.draw_skin(ask(&calls, "file", items)).await {
                Ok(trees) => trees[0]["error"].as_str().unwrap_or("none").to_string(),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(why), "{draw}, {time} time: {error}");
        }
    }
}
