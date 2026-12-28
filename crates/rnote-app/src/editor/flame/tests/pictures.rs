//! Draws each view of a flamegraph. `RNOTE_FLAME_SHOTS` is the folder that takes the pictures.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{HeadlessAppContext, WindowHandle, px, size};
use serde_json::json;

use super::super::*;
use crate::engine::Engine;
use crate::shell::Shell;
use crate::state::Saved;
use crate::vault::{self, EngineHandle, NoteBody, Vault};

/// An hour of a made up job, the same each time.
const JOB: &str = r#"let seed = 11;
const next = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const pick = (a) => a[Math.floor(next() * a.length)];
const names = {
  CPU: ["matmul", "relu", "softmax", "layer_norm", "adam_step", "tokenize", "decode"],
  "I/O": ["read_batch", "pread64", "io_uring_enter", "open_shard", "stat", "fsync"],
  Wait: ["futex_wait", "mutex_lock", "queue_pop"],
  Network: ["allreduce", "sendmsg", "recvmsg", "ring_step"],
};
const rows = [];
function grow(path, kind, value, depth) {
  const count = depth < 2 ? 3 : next() < 0.6 ? 1 : Math.floor(next() * 7) + 1;
  if (depth > 22 || value < 1) return rows.push({ path, kind, value, file: pick(["model.py", "loader.py"]), bytes: value * 1e6 });
  const parts = Array.from({ length: count }, () => next() ** 2.6 + 0.004);
  const all = parts.reduce((a, b) => a + b, 0) * (next() < 0.5 ? 1 : 1.1);
  if (all > parts.reduce((a, b) => a + b, 0)) rows.push({ path, kind, value: value * 0.09, file: "model.py", bytes: 5 });
  for (const part of parts) {
    const k = next() < 0.8 ? kind : pick(Object.keys(names));
    grow(`${path};${pick(names[k])}`, k, value * part / all, depth + 1);
  }
}
for (const [name, kind, value] of [["load_data", "I/O", 1116], ["forward", "CPU", 972], ["backward", "CPU", 720], ["sync", "Network", 504], ["checkpoint", "I/O", 288]])
  grow(name, kind, value, 1);
canvas.plot(flamegraph(rows, { path: "path", value: "value", fill: "kind", tip: ["file", "bytes"] }));"#;

struct Pictures {
    cx: HeadlessAppContext,
    w: WindowHandle<Shell>,
    theme: &'static str,
}

impl Pictures {
    fn new(theme: &'static str, job: &str) -> Self {
        let root = crate::test_dir().canonicalize().unwrap();
        let path = root.to_str().unwrap().to_string();
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui_apple::AppleTextSystem::new()),
            Arc::new(gpui_kit::assets::Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        let note = format!(
            "# Training job\n\nOne hour of the job on 512 ranks.\n\n```canvas\n{job}\n```\n\nThe loader waits for the disk.\n"
        );
        let vault = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::fonts::register(cx);
            crate::actions::bind_keys(cx);
            let call = rnote_client::script::theme::ThemeCall {
                at: "config.ts:1".into(),
                global: false,
                values: json!({ "mode": theme }),
                problem: None,
                skin: None,
                part: None,
                draw: None,
            };
            let (values, _) = rnote_client::script::theme::ThemeValues::read(&[call]);
            crate::theme::set_theme(cx, root.clone(), 0, values);
            cx.set_global(Saved::load_from(crate::test_dir()));
            cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
            let vault = cx.new(|cx| {
                let mut v = Vault::bare(path.clone(), cx);
                v.files = Arc::new(["Job.md"].iter().collect());
                let hash = vault::text_hash(&note);
                v.notes
                    .insert("Job.md".into(), NoteBody::Text(note.into(), hash.into()));
                v
            });
            vault::share(&vault, cx);
            vault
        });
        let w = cx
            .open_window(size(px(1180.), px(820.)), |window, cx| {
                cx.new(|cx| Shell::new(Some(path), None, window, cx))
            })
            .unwrap();
        let mut this = Self { cx, w, theme };
        this.w
            .update(&mut this.cx, |shell, _, cx| {
                let ws = shell.workspace().unwrap().clone();
                ws.update(cx, |w, cx| w.open_note("Job.md", cx));
            })
            .unwrap();
        for _ in 0..1000 {
            vault.update(&mut this.cx, |_, cx| cx.notify());
            this.settle();
            if this.flame().is_some() {
                this.settle();
                return this;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let faces = this.w.update(&mut this.cx, |shell, _, cx| {
            let ws = shell.workspace().unwrap().read(cx);
            ws.canvases().unwrap().faces()
        });
        panic!("no flamegraph: {faces:?}");
    }

    fn flame(&mut self) -> Option<Entity<FlamePlot>> {
        self.w
            .update(&mut self.cx, |shell, _, cx| {
                let ws = shell.workspace().unwrap().read(cx);
                ws.canvases().unwrap().flames().pop()
            })
            .unwrap()
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            let draw = |_, window: &mut Window, cx: &mut App| window.draw(cx).clear(cx);
            self.cx.update_window(self.w.into(), draw).unwrap();
        }
    }

    fn take(&mut self, name: &str) {
        self.settle();
        let image = self.cx.capture_screenshot(self.w.into()).unwrap();
        assert!(image.width() > 0);
        if let Some(out) = std::env::var_os("RNOTE_FLAME_SHOTS").map(PathBuf::from) {
            image
                .save(out.join(format!("{name}-{}.png", self.theme)))
                .unwrap();
        }
    }

    fn change(
        &mut self,
        view: &Entity<FlamePlot>,
        f: impl FnOnce(&mut FlamePlot, &mut Window, &mut Context<FlamePlot>),
    ) {
        self.cx
            .update_window(self.w.into(), |_, window, cx| {
                view.update(cx, |v, cx| f(v, window, cx));
                window.refresh();
            })
            .unwrap();
    }
}

#[test]
fn pictures() {
    for theme in ["dark", "light"] {
        let mut p = Pictures::new(theme, JOB);
        let flame = p.flame().unwrap();
        p.change(&flame, |v, _, _| v.over[0] = true);
        p.take("note");
        p.change(&flame, |v, window, cx| {
            let bounds = window.viewport_size();
            let at = gpui_kit::point(bounds.width * 0.45, bounds.height * 0.3);
            v.hover = Some(Hover {
                at,
                on: Under::Box(2),
            });
            v.find_text("read", false, window, cx);
        });
        p.take("note-find");
        p.change(&flame, |v, window, cx| {
            v.close_find(window, cx);
            v.hover = None;
            v.click(Under::Box(1));
            v.toggle_full(cx);
        });
        p.take("full");
        let full =
            p.w.update(&mut p.cx, |shell, _, _| shell.flame().unwrap().clone())
                .unwrap();
        p.change(&full, |v, window, cx| {
            v.show_all();
            v.set_tab(full::Tab::Functions, window, cx);
            v.move_chosen(3);
        });
        p.take("functions");
        p.change(&full, |v, window, cx| v.show_in_graph(window, cx));
        p.take("shown");
    }
}

/// The same job after its loader changed.
const CHANGED: &str = r#"const before = rows.concat([
  { path: "load_data;read_batch;pread64;page_fault", kind: "", value: 260 },
  { path: "load_data;read_batch;pread64;copy_to_user", kind: "", value: 150 },
]);
const slower = (path) => path.startsWith("sync") ? 1.24 : 1;
const after = rows.map((r) => ({ ...r, value: r.value * slower(r.path) })).concat([
  { path: "load_data;read_batch;uring_submit;uring_wait", kind: "", value: 130 },
  { path: "load_data;decode;crc32_check;hash_page", kind: "", value: 165 },
]);
canvas.plot(flamegraph(after, { path: "path", value: "value", before }));"#;

#[test]
fn pictures_of_two_runs() {
    let rows = &JOB[..JOB.rfind("canvas.plot").unwrap()];
    for theme in ["dark", "light"] {
        let mut p = Pictures::new(theme, &format!("{rows}{CHANGED}"));
        let flame = p.flame().unwrap();
        p.take("two-note");
        p.change(&flame, |v, window, _| {
            let bounds = window.viewport_size();
            let at = gpui_kit::point(bounds.width * 0.45, bounds.height * 0.3);
            v.over[0] = true;
            v.hover = Some(Hover {
                at,
                on: Under::Box(1),
            });
        });
        p.take("two-tip");
        p.change(&flame, |v, _, cx| {
            v.hover = None;
            v.flip_run();
            v.toggle_full(cx);
        });
        p.take("two-full");
        let full =
            p.w.update(&mut p.cx, |shell, _, _| shell.flame().unwrap().clone())
                .unwrap();
        p.change(&full, |v, window, cx| {
            v.set_tab(full::Tab::Functions, window, cx);
        });
        p.take("two-functions");
        p.change(&full, |v, window, cx| v.show_in_graph(window, cx));
        p.take("two-shown");
    }
}
