mod create;
mod panel;
mod rotate;
pub(super) use rotate::Rotation;
#[cfg(test)]
mod tests;
use super::*;
use crate::secret::valid_hint;
use crate::style::TITLE_LINE;
use gpui_kit::{Div, FontWeight};
use rnote_core::config::PasswordSource;

const AGE_HEADER: &str = "-----BEGIN AGE ENCRYPTED FILE-----";

#[cfg(test)]
thread_local! { static SEALED_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub(super) struct Form {
    pub(super) setup: bool,
    sealed: Option<(Arc<crate::paths::Paths>, bool)>,
    check: Option<String>,
    score: zxcvbn::Score,
    own: bool,
    purge: bool,
    old: Entity<InputState>,
    name: Entity<InputState>,
    pass: Entity<InputState>,
    again: Entity<InputState>,
    hint: Entity<InputState>,
    hint_open: bool,
    busy: bool,
    error: Option<SharedString>,
    _events: Vec<Subscription>,
}

/// The field `input` with no box around it.
pub(crate) fn bare(input: &Entity<InputState>, size: f32) -> Input {
    Styled::h(
        Input::new(input)
            .appearance(false)
            .bordered(false)
            .focus_bordered(false)
            .p_0()
            .w_full()
            .text_size(px(size))
            .line_height(px(size * 1.2)),
        px(size * 1.2),
    )
}

pub(super) fn heading(text: String, p: Skin) -> Div {
    div()
        .w_full()
        .text_color(fill(p.text))
        .text_size(px(30.))
        .line_height(px(36.))
        .font_weight(FontWeight::BOLD)
        .child(text)
}

/// The name of a secret note, set as that of each other note.
pub(super) fn title(text: String, look: &Look) -> Div {
    let size = look.sizes.title_size;
    heading(text, look.skin())
        .font_family(look.fonts.heading.clone())
        .text_size(px(size))
        .line_height(px(size * TITLE_LINE))
        .font_weight(FontWeight::SEMIBOLD)
}

fn sub(text: &'static str, p: Skin) -> Div {
    div()
        .mt(px(6.))
        .mb(px(24.))
        .line_height(px(p.sizes.ui(19.5)))
        .text_color(fill(p.muted))
        .child(text)
}

fn label(text: &'static str) -> Div {
    div().mb(px(6.)).font_weight(MEDIUM).child(text)
}

pub(super) fn action(
    id: &'static str,
    p: Skin,
    content: impl IntoElement,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui_kit::Stateful<Div> {
    let run = Rc::new(run);
    let key = run.clone();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .tab_stop(true)
        .focusable()
        .cursor_pointer()
        .text_size(px(p.sizes.ui(12.)))
        .text_color(fill(p.muted))
        .hover(move |s| s.text_color(fill(p.text)))
        .focus_visible(|s| s.underline())
        .child(content)
        .on_key_down(move |ev, win, cx| {
            if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                key(win, cx)
            }
        })
        .on_click(move |_, win, cx| run(win, cx))
}

fn button(
    text: &'static str,
    p: Skin,
    enabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let body = button_body(text, p, enabled);
    if enabled {
        action("submit", p, body, run).into_any_element()
    } else {
        body.into_any_element()
    }
}

enum Field {
    Hint,
    Password,
    Reveal,
}

fn field(
    input: &Entity<InputState>,
    kind: Field,
    again: Option<Entity<InputState>>,
    p: Skin,
    window: &Window,
    cx: &App,
) -> Div {
    let focused = input.focus_handle(cx).is_focused(window);
    let masked = input.read(cx).context_menu_capabilities().is_masked();
    let one = input.clone();
    h_flex()
        .w_full()
        .h(px(36.))
        .px(px(12.))
        .gap(px(8.))
        .border_1()
        .rounded(px(p.sizes.corner(7.)))
        .border_color(fill(if focused { p.text } else { p.line }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(bare(input, 14.).text_color(fill(p.text))),
        )
        .when(!matches!(kind, Field::Hint), |d| {
            crate::editor::password_clipboard(d, input)
        })
        .when(matches!(kind, Field::Reveal), |d| {
            d.child(action(
                "show",
                p,
                if masked { "Show" } else { "Hide" },
                move |window, cx| {
                    for i in std::iter::once(&one).chain(again.iter()) {
                        i.update(cx, |i, cx| i.set_masked(!masked, window, cx));
                    }
                    window.refresh();
                },
            ))
        })
}

fn column(
    id: PaneId,
    locked: bool,
    p: Skin,
    cx: &mut Context<Workspace>,
) -> gpui_kit::Stateful<Div> {
    v_flex()
        .id(("secret-page", id as usize))
        .size_full()
        .overflow_y_scroll()
        .items_center()
        .text_size(px(p.sizes.ui(13.)))
        .line_height(px(p.sizes.ui(18.)))
        .text_color(fill(p.text))
        .pt(px(if locked { 84. } else { 44. }))
        .pb(px(40.))
        .px(px(24.))
        .capture_key_down(
            cx.listener(move |w, ev: &gpui_kit::KeyDownEvent, window, cx| {
                if ev.keystroke.key == "tab" {
                    cx.stop_propagation();
                    if ev.keystroke.modifiers.shift {
                        window.focus_prev(cx)
                    } else {
                        window.focus_next(cx)
                    }
                }
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    w.close_tab(cx)
                }
            }),
        )
}

impl Workspace {
    fn choose_password(&mut self, own: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.secrets.form
            && !f.busy
            && f.own != own
        {
            f.own = own;
            f.error = None;
            f.score = zxcvbn::Score::Zero;
            for i in [&f.pass, &f.again, &f.hint] {
                i.update(cx, |i, cx| i.set_value("", window, cx));
            }
            f.pass.update(cx, |i, cx| {
                i.set_masked(true, window, cx);
                i.set_placeholder(
                    if own && self.secrets.panel.is_none() {
                        "4 random words are strong"
                    } else if own || f.setup {
                        "4 random words"
                    } else {
                        "Main password"
                    },
                    window,
                    cx,
                );
                if self.secrets.panel.is_some() {
                    i.focus(window, cx)
                }
            });
            f.again.update(cx, |i, cx| i.set_masked(true, window, cx));
            cx.notify();
        }
    }

    pub(crate) fn new_secret(&mut self, cx: &mut Context<Self>) {
        if self.vault.read(cx).config.lock_after_ms.is_none() {
            return;
        }
        if self.secrets.rotation.is_some() {
            if self.secrets.form.as_ref().is_some_and(|f| f.busy) {
                self.layout.open(CHANGE);
                self.layout_changed(cx);
                return;
            }
            self.layout.remove_path(CHANGE);
            self.secrets.rotation = None;
            self.secrets.form = None;
        }
        if self.secrets.panel.is_some() {
            self.dismiss_panel(cx);
        }
        if self.secrets.form.is_none() {
            self.load_check(true, cx);
        }
        self.layout.open(NEW);
        self.layout.keep(self.layout.focused, NEW);
        self.focus_note = true;
        self.layout_changed(cx);
    }

    pub(in crate::workspace) fn secret_open(&self, v: &PaneView) -> bool {
        v.tabs
            .get(v.active)
            .is_some_and(|path| self.secrets.open.contains_key(&(v.id, path.clone())))
    }

    pub(super) fn locked_page(
        &self,
        key: EdKey,
        v: &PaneView,
        p: Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prompt = &self.secrets.prompts[&key];
        let input = prompt.input.clone();
        let busy = matches!(prompt.state, PromptState::Opening);
        let (error, clue) = match &prompt.state {
            PromptState::WrongPassword(Some(hint)) => {
                (Some("That is not the password."), Some(hint.clone()))
            }
            PromptState::WrongPassword(None) => {
                (Some("That is not the password. Try again."), None)
            }
            PromptState::Failed(msg) => (Some(*msg), None),
            PromptState::Saving => (Some("Wait for the note to save first."), None),
            _ => (None, None),
        };
        let note = history_view::note_path_of(&key.1);
        let restoring = note.is_some();
        let vault = self.vault.read(cx);
        let source = vault
            .config
            .password
            .as_ref()
            .filter(|_| !restoring && vault.secrets.main.is_none())
            .filter(|_| !matches!(v.body, Some(NoteBody::Gone)));
        let failed = source.and_then(|_| vault.remember.source_failure());
        let (error, clue) = match (&prompt.state, &failed) {
            (PromptState::Locked, Some((why, hint))) => (Some(why.as_str()), hint.clone()),
            _ => (error, clue),
        };
        let waits = source
            .filter(|source| !matches!(source, PasswordSource::Text))
            .filter(|_| !busy && vault.remember.source_running());
        let retry = source
            .filter(|_| !busy && !vault.remember.can_source() && !vault.remember.source_pending());
        let subtitle = if restoring {
            "Enter the password for this version."
        } else if matches!(prompt.state, PromptState::MainRejected) {
            "Your main password does not open this note."
        } else if matches!(v.body, Some(NoteBody::Gone)) {
            "rnote cannot open this file."
        } else {
            "This note is locked."
        };
        let me = cx.weak_entity();
        let again = (me.clone(), key.clone());
        let body = v_flex()
            .w_full()
            .max_w(px(308.))
            .flex_none()
            .when(source.is_some(), |d| {
                d.child(
                    div()
                        .text_size(px(p.sizes.ui(16.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .mb(px(12.))
                        .child(format!("{} is locked", sidebar::tree::title(&key.1))),
                )
            })
            .when(source.is_none(), |d| {
                d.child(title(
                    sidebar::tree::title(note.unwrap_or(&key.1)).into(),
                    cx.global::<Look>(),
                ))
                .child(sub(subtitle, p))
            })
            .child(field(&input, Field::Reveal, None, p, window, cx))
            .when_some(error, |d, msg| {
                d.child(
                    div()
                        .mt(px(7.))
                        .text_size(px(p.sizes.ui(12.)))
                        .text_color(fill(p.error))
                        .child(msg.to_owned()),
                )
            })
            .when_some(waits, |d, source| {
                let name = crate::vault::remember::source_name(source);
                d.child(
                    div()
                        .mt(px(7.))
                        .text_size(px(p.sizes.ui(12.)))
                        .text_color(fill(p.muted))
                        .child(format!("Waiting for {name}...")),
                )
            })
            .when_some(clue, |d, h| {
                d.child(
                    div()
                        .mt(px(6.))
                        .text_size(px(p.sizes.ui(12.)))
                        .text_color(fill(p.muted))
                        .child(format!("Hint: {h}")),
                )
            })
            .child(
                h_flex()
                    .mt(px(18.))
                    .child(button(
                        if busy {
                            "Opening..."
                        } else if restoring {
                            "Restore"
                        } else {
                            "Unlock"
                        },
                        p,
                        !busy,
                        move |win, cx| {
                            let pass = input.read(cx).value().to_string();
                            me.update(cx, |w, cx| {
                                w.unlock(key.clone(), pass.into(), false, win, cx)
                            })
                            .ok();
                        },
                    ))
                    .when_some(retry, |d, source| {
                        let label = match source {
                            PasswordSource::Command { .. } | PasswordSource::Vault { .. } => {
                                format!("Run {} again", crate::vault::remember::source_name(source))
                            }
                            _ => "Use the password of config.ts".into(),
                        };
                        d.flex_wrap().gap(px(16.)).child(
                            action("password-retry", p, label, move |window, cx| {
                                let (me, key) = &again;
                                me.update(cx, |w, cx| {
                                    if let Some(prompt) = w.secrets.prompts.get_mut(key) {
                                        prompt.state = PromptState::Locked;
                                        let input = prompt.input.clone();
                                        input.update(cx, |i, cx| i.set_value("", window, cx));
                                    }
                                    w.secrets.wait_for_click.remove(key);
                                    w.retry_password(cx);
                                })
                                .ok();
                            })
                            .debug_selector(|| "password-retry".into()),
                        )
                    }),
            );
        column(v.id, true, p, cx).child(body).into_any_element()
    }

    pub(in crate::workspace) fn creation_page(
        &mut self,
        v: &PaneView,
        p: Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.vault.read(cx).config.lock_after_ms.is_none() {
            self.secrets.form = None;
            return div().child("Secret notes are off.").into_any_element();
        }
        self.start_idle(cx);
        let changing = v.tabs.get(v.active).is_some_and(|s| s == CHANGE);
        if changing {
            self.secrets.rotation.get_or_insert_default();
        }
        let panel = self.secrets.panel.is_some();
        let vault = self.vault.read(cx);
        let main = vault.secrets.main.is_some();
        if self.secrets.form.is_none() {
            let Some(check) = self.secrets.setup_check.take() else {
                if self.secrets.checking.is_none() {
                    self.load_check(true, cx);
                }
                return div().into_any_element();
            };
            let setup = changing
                || check.as_deref().is_none_or(|s| {
                    !s.trim_start().starts_with(AGE_HEADER)
                        || !s.trim_end().ends_with("-----END AGE ENCRYPTED FILE-----")
                });
            let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
            let key = (v.id, v.tabs.get(v.active).cloned().unwrap_or_default());
            let pass = self.password_input_at(
                key.clone(),
                if setup || main {
                    "4 random words are strong"
                } else {
                    "Main password"
                },
                window,
                cx,
            );
            let again = self.password_input_at(key.clone(), "", window, cx);
            let hint = cx
                .new(|cx| InputState::new(window, cx).placeholder("Something only you understand"));
            let old = self.password_input_at(key, "", window, cx);
            let events = [&name, &pass, &again, &hint, &old]
                .into_iter()
                .map(|i| {
                    cx.subscribe_in(i, window, |w, input, ev: &InputEvent, _, cx| {
                        if matches!(ev, InputEvent::Change)
                            && let Some(f) = &mut w.secrets.form
                            && *input == f.pass
                        {
                            f.score = score(&input.read(cx).value());
                        }
                        if matches!(ev, InputEvent::PressEnter { .. }) {
                            w.create_secret(cx)
                        }
                        cx.notify();
                    })
                })
                .collect();
            self.secrets.form = Some(Form {
                setup,
                sealed: None,
                score: zxcvbn::Score::Zero,
                check,
                hint,
                hint_open: false,
                own: false,
                old,
                purge: false,
                name,
                pass,
                again,
                busy: false,
                error: None,
                _events: events,
            });
        }
        let form = self.secrets.form.as_mut().unwrap();
        let vault = self.vault.read(cx);
        if form.setup
            && !panel
            && !changing
            && form
                .sealed
                .as_ref()
                .is_none_or(|(files, _)| !Arc::ptr_eq(files, &vault.files))
        {
            let sealed = vault.files.iter().any(|path| {
                #[cfg(test)]
                SEALED_CHECKS.set(SEALED_CHECKS.get() + 1);
                rnote_core::is_sealed_path(path)
            });
            form.sealed = Some((vault.files.clone(), sealed));
        }
        let form = self.secrets.form.as_ref().unwrap();
        if v.focused && self.focus_note {
            let first = if changing {
                &form.old
            } else if panel {
                &form.pass
            } else {
                &form.name
            };
            first.update(cx, |i, cx| i.focus(window, cx));
            self.focus_note = false;
        }
        let name = form.name.read(cx).value();
        let mut body = v_flex()
            .flex_none()
            .w_full()
            .max_w(px(392.))
            .child(
                bare(&form.name, p.sizes.title_size)
                    .font_family(cx.global::<Look>().fonts.heading.clone())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fill(p.text)),
            )
            .child(sub(
                if form.setup {
                    "Choose one password for all your secret notes."
                } else {
                    "Only the name stays visible."
                },
                p,
            ));
        if changing {
            if form.busy || self.secrets.rotation.as_ref().is_some_and(|r| r.finished) {
                return self.progress_page(v.id, p, cx);
            }
            if self
                .secrets
                .rotation
                .as_ref()
                .is_some_and(|r| r.moving.is_some())
            {
                body = v_flex()
                    .flex_none()
                    .w_full()
                    .max_w(px(392.))
                    .child(heading("Move to main password".into(), p))
                    .child(sub(
                        "Move everything this password opens to my main password",
                        p,
                    ))
                    .when(!main, |d| {
                        d.child(label("Main password")).child(field(
                            &form.old,
                            Field::Password,
                            None,
                            p,
                            window,
                            cx,
                        ))
                    })
                    .child(div().h(px(20.)));
                return self.change_footer(body, v.id, p, cx);
            }
            body = v_flex()
                .flex_none()
                .w_full()
                .max_w(px(392.))
                .child(heading("Change main password".into(), p))
                .child(sub(
                    "Use a new password for all the notes the old one opens.",
                    p,
                ))
                .child(label("Old password"))
                .child(field(&form.old, Field::Password, None, p, window, cx))
                .child(div().h(px(18.)));
        } else if panel {
            body = self.panel_head(p, cx);
        } else if !form.setup {
            for (own, title, help) in [
                (
                    false,
                    "Use my main password",
                    "Opens together with your other secret notes",
                ),
                (
                    true,
                    "Give this note its own password",
                    "Your main password will not open it",
                ),
            ] {
                let selected = own == form.own;
                let row = h_flex()
                    .items_start()
                    .py(px(7.))
                    .gap(px(10.))
                    .child(
                        div()
                            .mt(px(2.))
                            .size(px(14.))
                            .rounded_full()
                            .border(px(if selected { 4.5 } else { 1.4 }))
                            .border_color(if selected {
                                fill(p.text)
                            } else {
                                tint(p.text, 0.4)
                            }),
                    )
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .text_color(fill(p.text))
                                    .text_size(px(p.sizes.ui(13.)))
                                    .child(title),
                            )
                            .child(help),
                    );
                let me = cx.weak_entity();
                body = body.child(action(
                    if own { "own" } else { "main" },
                    p,
                    row,
                    move |window, cx| {
                        me.update(cx, |w, cx| w.choose_password(own, window, cx))
                            .ok();
                    },
                ));
            }
            body = body.child(div().h(px(20.)));
        }
        let pair = form.setup || form.own;
        if pair || !main {
            body = body
                .child(label(if changing {
                    "New password"
                } else if form.own {
                    "Password for this note"
                } else if form.setup {
                    "Password"
                } else {
                    "Main password"
                }))
                .child(field(
                    &form.pass,
                    Field::Reveal,
                    pair.then(|| form.again.clone()),
                    p,
                    window,
                    cx,
                ));
            if pair {
                let pass = form.pass.read(cx).value();
                let again = form.again.read(cx).value();
                let dark = p.page.0 < 0x808080;
                let ok = crate::theme::Color(if dark { 0x7cc79a } else { 0x2f7d4f });
                let mid = crate::theme::Color(if dark { 0xd9b45b } else { 0x9a6b00 });
                let (msg, color) = if pass.is_empty() {
                    (
                        if form.own {
                            "Nobody can reset it"
                        } else {
                            "At least as strong as 4 random words"
                        },
                        p.muted,
                    )
                } else if form.score == zxcvbn::Score::Four {
                    ("Strong", ok)
                } else if form.score == zxcvbn::Score::Three {
                    ("Almost. Add one more word", mid)
                } else {
                    ("Easy to guess. Add more words", p.error)
                };
                let same = if again.is_empty() {
                    ""
                } else if again != pass {
                    "Not the same yet"
                } else if form.score == zxcvbn::Score::Four {
                    "Same"
                } else {
                    ""
                };
                let me = cx.weak_entity();
                body = body
                    .child(
                        h_flex()
                            .justify_between()
                            .mt(px(7.))
                            .mb(px(18.))
                            .text_size(px(p.sizes.ui(12.)))
                            .text_color(fill(color))
                            .child(msg)
                            .child(action("suggest", p, "Suggest one", move |window, cx| {
                                me.update(cx, |w, cx| {
                                    if let Some(f) = &mut w.secrets.form {
                                        f.hint.update(cx, |i, cx| i.set_value("", window, cx));
                                        let pass = suggest();
                                        f.score = score(&pass);
                                        f.pass.update(cx, |i, cx| {
                                            i.set_value(pass, window, cx);
                                            i.set_masked(false, window, cx)
                                        });
                                        f.again.update(cx, |i, cx| {
                                            i.set_value("", window, cx);
                                            i.set_masked(false, window, cx);
                                            i.focus(window, cx)
                                        });
                                        cx.notify();
                                    }
                                })
                                .ok();
                            })),
                    )
                    .child(label("Again"))
                    .child(field(&form.again, Field::Password, None, p, window, cx))
                    .child(
                        h_flex()
                            .justify_between()
                            .mt(px(7.))
                            .min_h(px(17.))
                            .text_size(px(p.sizes.ui(12.)))
                            .text_color(fill(if pass == again { ok } else { p.muted }))
                            .child(same)
                            .when(!form.hint_open, |d| {
                                let me = cx.weak_entity();
                                d.child(action("add-hint", p, "Add a hint", move |window, cx| {
                                    me.update(cx, |w, cx| {
                                        if let Some(f) = &mut w.secrets.form {
                                            f.hint_open = true;
                                            f.hint.update(cx, |i, cx| i.focus(window, cx));
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                                }))
                            }),
                    );
                if form.hint_open {
                    let text = form.hint.read(cx).value();
                    let valid = valid_hint(&pass, &text);
                    body = body
                        .child(div().h(px(18.)))
                        .child(label("Hint"))
                        .child(field(&form.hint, Field::Hint, None, p, window, cx))
                        .child(
                            div()
                                .mt(px(7.))
                                .text_size(px(p.sizes.ui(12.)))
                                .text_color(fill(if valid { p.muted } else { p.error }))
                                .child(if valid {
                                    "Not secret. Anyone who has your notes can read it."
                                } else if text.chars().count() > 100 {
                                    "Use at most 100 characters."
                                } else {
                                    "This gives away a part of your password. Change the hint."
                                }),
                        );
                }
            }
            body = body.child(div().h(px(22.)));
        }
        if changing {
            return self.change_footer(body, v.id, p, cx);
        }
        if form.setup && !panel {
            let visible = if name.is_empty() {
                "The name stays visible.".into()
            } else {
                format!("The name \"{name}\" stays visible.")
            };
            let first = "Nobody can reset it.";
            let warning = format!(
                "{first} If you lose the password, your secret notes are gone, so keep it in your password manager. {visible}"
            );
            let emphasis = gpui_kit::HighlightStyle {
                color: Some(fill(p.text)),
                font_weight: Some(MEDIUM),
                ..Default::default()
            };
            body = body.child(
                div()
                    .border_t_1()
                    .border_color(fill(p.line))
                    .pt(px(14.))
                    .mb(px(18.))
                    .line_height(px(p.sizes.ui(20.)))
                    .text_color(fill(p.muted))
                    .child(
                        gpui_kit::StyledText::new(warning)
                            .with_highlights([(0..first.len(), emphasis)]),
                    ),
            );
            if matches!(form.sealed, Some((_, true))) {
                body = body.child(
                    div()
                        .mb(px(18.))
                        .text_color(fill(p.error))
                        .child("Existing secret notes still need their original passwords."),
                );
            }
        }
        let me = cx.weak_entity();
        let cancel = me.clone();
        if panel {
            return self.panel_footer(body, p, main, cx);
        }
        body = body
            .when_some(form.error.clone(), |d, msg| {
                d.child(div().text_color(fill(p.error)).mb(px(12.)).child(msg))
            })
            .child(
                h_flex()
                    .gap(px(16.))
                    .child(button(
                        if form.busy {
                            "Creating..."
                        } else {
                            "Create secret note"
                        },
                        p,
                        form.ready(main, cx),
                        move |_, cx| {
                            me.update(cx, |w, cx| w.create_secret(cx)).ok();
                        },
                    ))
                    .child(action("cancel", p, "Cancel", move |_, cx| {
                        cancel.update(cx, |w, cx| w.close_tab(cx)).ok();
                    })),
            );
        column(v.id, false, p, cx).child(body).into_any_element()
    }
}

pub(super) fn score(pass: &str) -> zxcvbn::Score {
    zxcvbn::zxcvbn(pass, &[]).score()
}

fn suggest() -> String {
    use rand::TryRngCore;
    let words = bip39::Language::English.word_list();
    let mut bytes = [0; 10];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .expect("System randomness unavailable");
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| words[usize::from(u16::from_le_bytes(*b)) % words.len()])
        .collect::<Vec<_>>()
        .join("-")
}

pub(super) fn button_body(text: &'static str, p: Skin, enabled: bool) -> Div {
    h_flex()
        .justify_center()
        .h(px(34.))
        .px(px(16.))
        .rounded(px(p.sizes.corner(7.)))
        .font_weight(MEDIUM)
        .text_size(px(p.sizes.ui(13.)))
        .map(|d| match enabled {
            true => d.bg(fill(p.text)).text_color(fill(p.page)),
            false => d.bg(tint(p.text, 0.08)).text_color(fill(p.muted)),
        })
        .child(text)
}
