//! Daily notes and templates, with the prompts that a template asks.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::component::h_flex;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Focusable, Subscription, Window, div, px};
use rnote_client::script::{DailyNoteSpec, ExtError, validate_vault_path};
use rnote_core::{RenderedTemplate, TemplateContext, TemplatePrompt, VaultConfig};
use serde_json::{Value, json};

use super::vault_files::Stamp;
use super::{Caret, Workspace, is_note_path, vault_files};
use crate::editor::EditorView;
use crate::sidebar;
use crate::style::{BANNER_H, BUTTON_GAP, TAB_PAD};
use crate::theme::{Skin, fill};

/// What a template is expanded into once its prompts are answered.
pub(super) enum TemplateTarget {
    /// The caret of this editor.
    Insert(Entity<EditorView>),
    /// A new note at this vault path.
    New(String),
    /// A new note with the first free name.
    Untitled,
}

/// A template that waits for the answers to its `{{?name}}` prompts, one at a time.
pub(super) struct PromptBar {
    pub(super) target: TemplateTarget,
    pub(super) src: String,
    pub(super) ctx: TemplateContext,
    pub(super) prompts: Vec<TemplatePrompt>,
    pub(super) answers: HashMap<String, String>,
    ix: usize,
    pub(super) input: Entity<InputState>,
    pub(super) _sub: Subscription,
}

fn daily_input(at: &Stamp) -> Value {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    // Sakamoto's day of the week, https://en.wikipedia.org/wiki/Determination_of_the_day_of_the_week
    const SHIFT: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = at.year - i32::from(at.month < 3);
    let shift = SHIFT[(at.month as usize - 1) % 12];
    let day = (y + y / 4 - y / 100 + y / 400 + shift + at.day as i32).rem_euclid(7) as usize;
    json!({
        "date": at.format("YYYY-MM-DD"),
        "year": at.year,
        "month": at.month,
        "day": at.day,
        "weekday": DAYS[day],
        "isWeekend": day == 0 || day == 6,
    })
}

impl Workspace {
    /// Opens today's daily note, made from the daily template when it is not there.
    /// Cmd+Option+T and Today on the start page both come here. A template with
    /// prompts asks them first.
    pub fn open_daily_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !*self.ext.ready.borrow() {
            let mut ready = self.ext.ready.subscribe();
            cx.spawn_in(window, async move |this, cx| {
                let _ = ready.wait_for(|ready| *ready).await;
                this.update_in(cx, |w, window, cx| w.open_loaded_daily(window, cx))
                    .ok();
            })
            .detach();
            return;
        }
        self.open_loaded_daily(window, cx);
    }

    fn open_loaded_daily(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = Stamp::now();
        let Some(script) = self
            .ext
            .script
            .as_ref()
            .filter(|_| self.ext_manifest.has_daily_note)
        else {
            self.open_default_daily(at, window, cx);
            return;
        };
        let input = daily_input(&at);
        let gen_now = self.ext_gen;
        let root_now = self.vault_root(cx);
        let spec = script.daily(input);
        cx.spawn_in(window, async move |this, cx| {
            let spec = spec.await;
            this.update_in(cx, |w, window, cx| {
                if !w.ext.left && w.ext_gen == gen_now && w.vault_root(cx) == root_now {
                    w.open_ext_daily(spec, at, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens what the `daily` function chose; the default daily note when it chose nothing
    /// or what it chose cannot be used.
    fn open_ext_daily(
        &mut self,
        spec: Result<Option<DailyNoteSpec>, ExtError>,
        at: Stamp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec = spec.and_then(|spec| match spec {
            Some(spec) if !is_note_path(&spec.path) => {
                Err(ExtError::Output(format!("not a note path: {}", spec.path)))
            }
            Some(spec) => validate_vault_path(&spec.path).map(|()| Some(spec)),
            None => Ok(None),
        });
        let spec = match spec {
            Ok(Some(spec)) => spec,
            other => {
                if let Err(e) = other {
                    self.set_notice(format!("daily: {e}"), cx);
                }
                self.open_default_daily(at, window, cx);
                return;
            }
        };
        let path = vault_files::resolve_daily_case(self.vault.read(cx).files.iter(), &spec.path);
        if self.vault.read(cx).files.contains(&path) {
            self.open_note(&path, cx);
            return;
        }
        let title = sidebar::tree::title(&path).to_string();
        let folder = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let ctx = at.context(&title, folder);
        let src = spec.template.unwrap_or_else(|| "# {{title}}\n".into());
        let note = path.clone();
        self.with_ext_vars(
            &src.clone(),
            &ctx.clone(),
            note,
            window,
            cx,
            move |w, vars, _, cx| {
                let prompts = vault_files::prompt_defaults(&src);
                let rendered = vault_files::render_with(&src, &ctx, &prompts, &vars);
                w.create_from(path, rendered, cx);
            },
        );
    }

    fn open_default_daily(&mut self, at: Stamp, window: &mut Window, cx: &mut Context<Self>) {
        let (root, cfg) = self.vault_config(cx);
        let Some(raw_path) = vault_files::daily_path(&cfg, &at) else {
            self.set_notice(
                "The format of daily gives a path outside the daily folder.".into(),
                cx,
            );
            return;
        };
        let path = vault_files::resolve_daily_case(self.vault.read(cx).files.iter(), &raw_path);
        if self.vault.read(cx).files.contains(&path) {
            self.open_note(&path, cx);
            return;
        }
        let src = vault_files::daily_template_source(&root, &cfg).unwrap_or_default();
        let title = at.format(&cfg.daily_format);
        let ctx = at.context(&title, cfg.daily_dir.trim_matches('/'));
        if !rnote_core::find_prompts(&src).is_empty() {
            self.ask_template(TemplateTarget::New(path), src, ctx, window, cx);
            return;
        }
        let note = path.clone();
        self.with_ext_vars(&src, &ctx, note, window, cx, move |w, vars, _, cx| {
            w.create_default_daily(path, &root, &cfg, &at, &vars, cx);
        });
    }

    fn create_default_daily(
        &mut self,
        path: String,
        root: &std::path::Path,
        cfg: &VaultConfig,
        at: &Stamp,
        vars: &BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(daily) = vault_files::daily_note(root, cfg, at, vars) else {
            return;
        };
        if daily.template_missing {
            let name = cfg.daily_template.as_deref().unwrap_or_default();
            self.set_notice(format!("No readable daily template {name}."), cx);
        }
        self.create_from(path, daily.text, cx);
    }

    fn create_from(&mut self, path: String, rendered: RenderedTemplate, cx: &mut Context<Self>) {
        // A second press can land while a `variable` still runs for the first.
        if self.vault.read(cx).files.contains(&path) {
            self.open_note(&path, cx);
            return;
        }
        let cursor = rendered.cursor;
        let made = self
            .vault
            .update(cx, |v, cx| v.create(path, rendered.text, cx));
        cx.spawn(async move |this, cx| {
            if let Some(path) = made.await {
                this.update(cx, |w, cx| {
                    w.open_note(&path, cx);
                    if let Some(at) = cursor {
                        w.caret_after_open(&path, Caret::Byte(at), cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// The template files to pick from, or None with a notice when there is no note to
    /// insert into or no template.
    pub fn template_choices(&mut self, cx: &mut Context<Self>) -> Option<Vec<String>> {
        if self.focused_editor().is_none() {
            self.set_notice("Open a note to insert a template into.".into(), cx);
            return None;
        }
        let (root, cfg) = self.vault_config(cx);
        let files = vault_files::template_files(&root, &cfg);
        if files.is_empty() {
            self.set_notice(format!("No templates in {}.", cfg.templates_dir), cx);
            return None;
        }
        Some(files)
    }

    /// Types the template file `path` (a vault path), expanded, at the caret of the
    /// focused note and gives that note the keyboard.
    pub fn insert_template(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.focused_editor() else {
            return;
        };
        let Some(src) = self.read_template(path, cx) else {
            return;
        };
        let note = self.layout.current().unwrap_or_default();
        let folder = note.rsplit_once('/').map_or("", |(d, _)| d);
        let ctx = Stamp::now().context(sidebar::tree::title(note), folder);
        self.ask_template(TemplateTarget::Insert(view), src, ctx, window, cx);
    }

    /// Makes a note in the root of the vault from the template file `path` (a vault path).
    pub fn new_from_template(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(src) = self.read_template(path, cx) else {
            return;
        };
        let note = self.untitled(cx);
        let ctx = Stamp::now().context(sidebar::tree::title(&note), "");
        self.ask_template(TemplateTarget::Untitled, src, ctx, window, cx);
    }

    fn untitled(&self, cx: &gpui_kit::App) -> String {
        sidebar::tree::untitled(&self.vault.read(cx).files)
    }

    fn read_template(&mut self, path: &str, cx: &mut Context<Self>) -> Option<String> {
        let read =
            vault_files::read_in_vault(&self.vault_root(cx), path, rnote_client::safe_fs::MAX_TEXT);
        read.inspect_err(|e| self.set_notice(format!("Cannot read {path}: {e}"), cx))
            .ok()
    }

    /// Expands `src` into `target` now, or after the user answers its prompts.
    fn ask_template(
        &mut self,
        target: TemplateTarget,
        src: String,
        ctx: TemplateContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompts = rnote_core::find_prompts(&src);
        let Some(first) = prompts.first() else {
            self.finish_template(target, &src, &ctx, &HashMap::new(), window, cx);
            return;
        };
        let default = first.default.clone().unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(default));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus => this.focus_note = false,
                InputEvent::PressEnter { .. } => this.answer_prompt(window, cx),
                _ => {}
            },
        );
        input.update(cx, |i, cx| i.focus(window, cx));
        self.focus_note = false;
        self.prompt_bar = Some(PromptBar {
            target,
            src,
            ctx,
            prompts,
            answers: HashMap::new(),
            ix: 0,
            input,
            _sub: sub,
        });
        cx.notify();
    }

    /// Keeps the typed answer, then shows the next prompt or expands the template.
    pub(super) fn answer_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.prompt_bar.as_mut() else {
            return;
        };
        let typed = bar.input.read(cx).value().to_string();
        bar.answers.insert(bar.prompts[bar.ix].name.clone(), typed);
        bar.ix += 1;
        if let Some(next) = bar.prompts.get(bar.ix) {
            let default = next.default.clone().unwrap_or_default();
            bar.input
                .update(cx, |i, cx| i.set_value(default, window, cx));
            cx.notify();
            return;
        }
        if let Some(bar) = self.prompt_bar.take() {
            self.finish_template(bar.target, &bar.src, &bar.ctx, &bar.answers, window, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_prompt(&mut self, cx: &mut Context<Self>) {
        if self.prompt_bar.take().is_some() {
            self.focus_note = true;
            cx.notify();
        }
    }

    fn finish_template(
        &mut self,
        target: TemplateTarget,
        src: &str,
        ctx: &TemplateContext,
        answers: &HashMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note_path = match &target {
            TemplateTarget::Insert(view) => self.ed_of(view).map(|ed| ed.key.1.clone()),
            TemplateTarget::New(path) => Some(path.clone()),
            TemplateTarget::Untitled => Some(self.untitled(cx)),
        };
        let (owned, mut ctx_owned, answers) = (src.to_string(), ctx.clone(), answers.clone());
        self.with_ext_vars(
            src,
            ctx,
            note_path.unwrap_or_default(),
            window,
            cx,
            move |w, vars, window, cx| {
                if matches!(target, TemplateTarget::Untitled) {
                    ctx_owned.title = sidebar::tree::title(&w.untitled(cx)).into();
                }
                let rendered = vault_files::render_with(&owned, &ctx_owned, &answers, &vars);
                w.put_template(target, rendered, window, cx);
            },
        );
    }

    fn put_template(
        &mut self,
        target: TemplateTarget,
        rendered: RenderedTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            TemplateTarget::Insert(view) => {
                // The note can close while a `variable` runs.
                if self.ed_of(&view).is_none() {
                    self.set_notice("The note of the template is closed.".into(), cx);
                    return;
                }
                view.update(cx, |e, cx| {
                    let start = e.selection_range().map_or(0, |r| r.start);
                    e.insert(&rendered.text, cx);
                    if let Some(rel) = rendered.cursor {
                        e.go_to_byte(start + rel, cx);
                    }
                });
                self.focus_uncovered(view.focus_handle(cx), window, cx);
            }
            TemplateTarget::New(path) => self.create_from(path, rendered, cx),
            // The name of the start can be taken by now.
            TemplateTarget::Untitled => self.create_from(self.untitled(cx), rendered, cx),
        }
    }

    /// The prompt line of the focused pane: the prompt's name, and the field with its
    /// answer. Enter keeps the answer and Escape drops the template.
    pub(super) fn prompt_line(
        &self,
        p: Skin,
        text_x: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bar = self.prompt_bar.as_ref()?;
        let name = &bar.prompts[bar.ix].name;
        let label = if bar.prompts.len() > 1 {
            format!("{name} ({}/{})", bar.ix + 1, bar.prompts.len())
        } else {
            name.clone()
        };
        let input = Styled::h(
            Input::new(&bar.input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .p_0()
                .text_size(px(p.sizes.small()))
                .text_color(fill(p.text))
                .w_full(),
            px(p.sizes.small() * 1.4),
        );
        Some(
            h_flex()
                .id("template-prompt")
                .w_full()
                .flex_none()
                .h(px(BANNER_H))
                .pl(px(text_x))
                .pr(px(TAB_PAD))
                .gap(px(BUTTON_GAP))
                .items_center()
                .border_b_1()
                .border_color(fill(p.line))
                .text_size(px(p.sizes.small()))
                .text_color(fill(p.muted))
                .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel_prompt(cx)))
                .child(div().flex_none().child(label))
                .child(div().flex_1().min_w_0().child(input))
                .into_any_element(),
        )
    }
}
