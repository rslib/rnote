//! How the Configuration page looks.

use super::super::SettingsView;
use super::super::draw::{Cards, boxed, press};
use crate::theme::{Look, Skin, fill, tint};
use gpui_kit::component::input::{
    Editor, Enter, Escape, GutterStyle, IndentInline, MoveDown, MoveUp, Paste, Redo, Undo,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, SharedString, Window, div, px, relative};

/// The text of the code, in px. A line is `LINE` px high.
pub(super) const TEXT: f32 = 12.5;
const LINE: f32 = 20.0;
const NUMBERS_GAP: f32 = 14.0;
const STATE_H: f32 = 32.0;

type Run = fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>);

impl SettingsView {
    /// The page under `notes`, which are about the scripts and the file.
    pub(in super::super) fn code_page(
        &self,
        notes: Vec<AnyElement>,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Div {
        let problems = self.code_problems(self.scope);
        let pane = self.code_pane(&problems, p, cx);
        v_flex()
            .debug_selector(|| "code-page".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .when(!notes.is_empty(), |d| {
                let top = v_flex().flex_none().items_center().px(px(20.)).pt(px(16.));
                d.child(top.children(notes))
            })
            .children(self.code_question(p, cx))
            .child(div().relative().flex_1().min_h_0().children(pane))
            .child(self.code_state(problems, p, cx))
            .children(self.code_list(p, tones.tones, cx))
    }

    fn code_pane(
        &self,
        problems: &[(Option<usize>, String)],
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let buffer = self.code.buffer(self.scope)?;
        buffer.skin.set(p);
        buffer.marks.borrow_mut().problems = problems
            .iter()
            .filter_map(|(line, _)| line.map(|line| line.saturating_sub(1)))
            .collect();
        let numbers = GutterStyle::default()
            .with_gap(px(NUMBERS_GAP))
            .with_line_number_color(tint(p.muted, 0.6))
            .with_active_line_number_color(fill(p.muted));
        let editor = Editor::new(&buffer.editor)
            .appearance(false)
            .bordered(false)
            .gutter_style(numbers)
            .aria_label("config.ts")
            .font_family(cx.global::<Look>().fonts.code.clone())
            .text_size(px(TEXT))
            .line_height(px(LINE))
            .size_full();
        let pane = div()
            .debug_selector(|| "code".into())
            .size_full()
            .pl(px(9.))
            .pt(px(6.))
            .child(div().size_full().track_focus(&buffer.area).child(editor))
            .capture_action(cx.listener(|this, _: &Undo, _, _| this.code.shortcut = true))
            .capture_action(cx.listener(|this, _: &Redo, _, _| this.code.shortcut = true))
            .capture_action(cx.listener(|this, _: &Paste, _, _| this.code.shortcut = true));
        // The editor has these keys, so only an open list may take them before it.
        let has_list = self.code.list.is_some();
        Some(pane.when(has_list, |d| {
            d.capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.step_list(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.step_list(true, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                this.take_item(None, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                this.take_item(None, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                this.close_list(cx);
                cx.stop_propagation();
            }))
        }))
    }

    /// The question about the text of the config shows.
    pub(in super::super) fn asks_code(&self) -> bool {
        let buffer = self.code.buffer(self.scope);
        self.code.asks || buffer.is_some_and(|buffer| buffer.conflict)
    }

    /// The bar over the text: about a text that cannot be saved, or a file that changed.
    fn code_question(&self, p: Skin, cx: &mut Context<Self>) -> Option<Div> {
        let buffer = self.code.buffer(self.scope)?;
        let (id, text, buttons): (_, _, [(&'static str, Run); 2]) = if self.code.asks {
            (
                "code-asks",
                "Your text is not saved.",
                [
                    ("Close without saving", |this, window, cx| {
                        this.close_without_saving(window, cx);
                    }),
                    ("Keep editing", |this, window, cx| {
                        this.keep_editing(window, cx);
                    }),
                ],
            )
        } else if buffer.conflict {
            (
                "code-conflict",
                "The file changed outside this page. Your text is still here.",
                [
                    ("Take the new text", |this, window, cx| {
                        this.take_new_text(window, cx);
                    }),
                    ("Keep mine", |this, window, cx| {
                        this.keep_my_text(window, cx);
                    }),
                ],
            )
        } else {
            return None;
        };
        let buttons = buttons.map(|(name, run)| {
            let button = div()
                .id(name)
                .debug_selector(move || name.into())
                .tab_stop(true)
                .focusable()
                .flex_none();
            boxed(press(button, cx, run), &name.into(), p)
        });
        let bar = h_flex()
            .debug_selector(move || id.into())
            .flex_none()
            .w_full()
            .min_h(px(46.))
            .px(px(16.))
            .py(px(8.))
            .gap(px(10.))
            .border_b_1()
            .border_color(fill(p.line))
            .bg(fill(p.popup))
            .text_size(px(p.sizes.ui(12.)))
            .child(div().flex_1().min_w_0().child(text))
            .children(buttons);
        Some(bar)
    }

    /// One line at the bottom of the page.
    pub(in super::super) fn code_says(
        &self,
        problem: Option<(Option<usize>, String)>,
    ) -> SharedString {
        let Some(buffer) = self.code.buffer(self.scope) else {
            return Default::default();
        };
        if let Some((line, why)) = problem {
            let end = if why.ends_with('.') { "" } else { "." };
            let line = line.map(|line| format!("Line {line}: "));
            // Only a text that was not written leaves the old settings.
            let stays = match buffer.refused {
                Some(_) => " Your last good settings stay.",
                None => "",
            };
            let text = format!("{}{why}{end}{stays}", line.unwrap_or_default());
            return text.into();
        }
        let text = if self.is_saving() {
            "Saving..."
        } else if buffer.dirty {
            if cfg!(target_os = "macos") {
                "Not saved. Cmd+S saves it."
            } else {
                "Not saved. Ctrl+S saves it."
            }
        } else if buffer.base.is_none() {
            "No file yet. The first save makes it."
        } else if self.open.is_none() {
            "rnote checks this file when a vault opens."
        } else {
            "No problems."
        };
        text.into()
    }

    fn code_state(
        &self,
        problems: Vec<(Option<usize>, String)>,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = self.scope;
        let says = v_flex()
            .id("code-state")
            .debug_selector(|| "code-state".into())
            .flex_1()
            .min_w_0();
        let says = if problems.is_empty() {
            says.child(div().truncate().child(self.code_says(None)))
        } else {
            let rows = problems.into_iter().enumerate().map(|(i, problem)| {
                let line = problem.0;
                let row = div()
                    .id(("code-problem", i))
                    .debug_selector(move || format!("code-problem-{i}"))
                    .when(line.is_some(), |row| {
                        row.tab_stop(true)
                            .focusable()
                            .hover(|d| d.underline())
                            .focus_visible(|d| d.underline())
                    })
                    .flex_none()
                    .child(self.code_says(Some(problem)));
                match line {
                    Some(line) => press(row, cx, move |this, window, cx| {
                        this.go_to_code(scope, Some(line), window, cx);
                    }),
                    None => row,
                }
            });
            says.max_h(px(STATE_H * 4.))
                .overflow_y_scroll()
                .when_some(self.code.buffer(scope), |d, buffer| {
                    d.track_scroll(&buffer.problem_scroll)
                })
                .gap(px(4.))
                .text_color(fill(p.error))
                .children(rows)
        };
        let quiet = |id: &'static str, text: SharedString, cx: &mut Context<Self>, run: Run| {
            let button = div()
                .id(id)
                .debug_selector(move || id.into())
                .tab_stop(true)
                .focusable()
                .flex_none()
                .border_b_1()
                .border_color(fill(p.line))
                .hover(|d| d.text_color(fill(p.text)))
                .focus_visible(|d| d.text_color(fill(p.text)).border_color(fill(p.text)))
                .child(text);
            press(button, cx, run)
        };
        h_flex()
            .flex_none()
            .w_full()
            .min_h(px(STATE_H))
            .px(px(16.))
            .py(px(4.))
            .gap(px(14.))
            .border_t_1()
            .border_color(fill(p.line))
            .text_size(px(p.sizes.ui(12.)))
            .text_color(fill(p.muted))
            .child(says)
            .child(
                div()
                    .min_w_0()
                    .max_w(relative(0.4))
                    .truncate()
                    .child(self.code_path()),
            )
            .child(quiet(
                "open-file",
                "Open in your editor".into(),
                cx,
                |this, window, cx| this.open_file(this.scope, window, cx),
            ))
    }
}
