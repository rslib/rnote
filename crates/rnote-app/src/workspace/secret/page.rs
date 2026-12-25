use super::*;
use crate::secret::{hint, read_check, set_hint, valid_hint};
use gpui_kit::{Div, FontWeight};

pub(super) struct Form {
    pub(super) setup: bool,
    check: Option<String>,
    own: bool,
    name: Entity<InputState>,
    pass: Entity<InputState>,
    again: Entity<InputState>,
    hint: Entity<InputState>,
    hint_open: bool,
    busy: bool,
    error: Option<&'static str>,
    _events: Vec<Subscription>,
}

fn bare(input: &Entity<InputState>, size: f32) -> Input {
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

pub(super) fn heading(text: String, p: Palette) -> Div {
    div()
        .w_full()
        .text_color(fill(p.ink))
        .text_size(px(30.))
        .line_height(px(36.))
        .font_weight(FontWeight::BOLD)
        .child(text)
}

fn sub(text: &'static str, p: Palette) -> Div {
    div()
        .mt(px(6.))
        .mb(px(24.))
        .line_height(px(19.5))
        .text_color(fill(p.muted))
        .child(text)
}

fn label(text: &'static str) -> Div {
    div().mb(px(6.)).font_weight(MEDIUM).child(text)
}

fn action(
    id: &'static str,
    p: Palette,
    content: impl IntoElement,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui_kit::Stateful<Div> {
    let run = Rc::new(run);
    let key = run.clone();
    div()
        .id(id)
        .tab_stop(true)
        .focusable()
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(fill(p.muted))
        .hover(move |s| s.text_color(fill(p.ink)))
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
    p: Palette,
    enabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let body = h_flex()
        .h(px(34.))
        .px(px(16.))
        .rounded(px(7.))
        .font_weight(MEDIUM)
        .text_size(px(13.))
        .map(|d| match enabled {
            true => d.bg(fill(p.ink)).text_color(fill(p.paper)),
            false => d.bg(tint(p.ink, 0.08)).text_color(fill(p.muted)),
        })
        .child(text);
    if enabled {
        action("submit", p, body, run).into_any_element()
    } else {
        body.into_any_element()
    }
}

fn field(
    input: &Entity<InputState>,
    show: bool,
    again: Option<Entity<InputState>>,
    p: Palette,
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
        .rounded(px(7.))
        .border_color(fill(if focused { p.ink } else { p.hairline }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(bare(input, 14.).text_color(fill(p.ink))),
        )
        .when(show, |d| {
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
    p: Palette,
    cx: &mut Context<Workspace>,
) -> gpui_kit::Stateful<Div> {
    v_flex()
        .id(("secret-page", id as usize))
        .size_full()
        .overflow_y_scroll()
        .items_center()
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(fill(p.ink))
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
    pub(crate) fn new_secret(&mut self, cx: &mut Context<Self>) {
        if self.vault.read(cx).config.lock_after_ms.is_none() {
            return;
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
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prompt = &self.secrets.prompts[&key];
        let input = prompt.input.clone();
        let own = prompt.error == Some("Your main password does not open this note.");
        let restoring = history_view::is_history_tab(&key.1);
        let subtitle = if restoring {
            "Enter the password for this version."
        } else if own {
            "Your main password does not open this note."
        } else if matches!(v.body, Some(NoteBody::Gone)) {
            "rnote cannot open this file."
        } else {
            "This note is locked."
        };
        let me = cx.weak_entity();
        let clue = prompt
            .error
            .filter(|e| e.starts_with("That is not"))
            .and_then(|_| hint(Path::new(&self.vault.read(cx).path), &key.1));
        let body = v_flex()
            .w_full()
            .max_w(px(292.))
            .flex_none()
            .child(heading(sidebar::tree::title(&key.1).into(), p))
            .child(sub(subtitle, p))
            .child(field(&input, true, None, p, window, cx))
            .when_some(prompt.error.filter(|_| !own), |d, msg| {
                d.child(
                    div()
                        .mt(px(7.))
                        .text_size(px(12.))
                        .text_color(fill(p.rule))
                        .child(if clue.is_some() {
                            "That is not the password."
                        } else {
                            msg
                        }),
                )
            })
            .when_some(clue, |d, h| {
                d.child(
                    div()
                        .mt(px(6.))
                        .text_size(px(12.))
                        .text_color(fill(p.muted))
                        .child(format!("Hint: {h}")),
                )
            })
            .child(h_flex().mt(px(18.)).child(button(
                if prompt.busy {
                    "Opening..."
                } else if restoring {
                    "Restore"
                } else {
                    "Unlock"
                },
                p,
                !prompt.busy,
                move |win, cx| {
                    let pass = input.read(cx).value().to_string();
                    me.update(cx, |w, cx| {
                        w.unlock(key.clone(), pass.into(), false, win, cx)
                    })
                    .ok();
                },
            )));
        column(v.id, true, p, cx).child(body).into_any_element()
    }

    pub(in crate::workspace) fn creation_page(
        &mut self,
        v: &PaneView,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.vault.read(cx).config.lock_after_ms.is_none() {
            self.secrets.form = None;
            return div().child("Secret notes are off.").into_any_element();
        }
        self.start_idle(cx);
        let vault = self.vault.read(cx);
        let root = PathBuf::from(&vault.path);
        let main = self.secrets.main(&root).is_some();
        if self.secrets.form.is_none() {
            let check = read_check(&root);
            let setup = check.as_deref().is_none_or(|s| {
                !s.trim_start()
                    .starts_with("-----BEGIN AGE ENCRYPTED FILE-----")
                    || !s.trim_end().ends_with("-----END AGE ENCRYPTED FILE-----")
            });
            let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
            let pass = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(if setup || main {
                        "4 random words are strong"
                    } else {
                        "Main password"
                    })
            });
            let again = cx.new(|cx| InputState::new(window, cx).masked(true));
            let hint = cx
                .new(|cx| InputState::new(window, cx).placeholder("Something only you understand"));
            let events = [&name, &pass, &again, &hint]
                .into_iter()
                .map(|i| {
                    cx.subscribe_in(i, window, |w, _, ev: &InputEvent, _, cx| {
                        if matches!(ev, InputEvent::PressEnter { .. }) {
                            w.create_secret(cx)
                        }
                        cx.notify();
                    })
                })
                .collect();
            self.secrets.form = Some(Form {
                setup,
                check,
                hint,
                hint_open: false,
                own: false,
                name,
                pass,
                again,
                busy: false,
                error: None,
                _events: events,
            });
        }
        let form = self.secrets.form.as_ref().unwrap();
        if v.focused && self.focus_note {
            form.name.update(cx, |i, cx| i.focus(window, cx));
            self.focus_note = false;
        }
        let name = form.name.read(cx).value();
        let mut body = v_flex()
            .flex_none()
            .w_full()
            .max_w(px(392.))
            .child(
                bare(&form.name, 30.)
                    .font_weight(FontWeight::BOLD)
                    .text_color(fill(p.ink)),
            )
            .child(sub(
                if form.setup {
                    "Choose one password for all your secret notes."
                } else {
                    "Only the name stays visible."
                },
                p,
            ));
        if !form.setup {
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
                                fill(p.ink)
                            } else {
                                tint(p.ink, 0.4)
                            }),
                    )
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .text_color(fill(p.ink))
                                    .text_size(px(13.))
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
                        me.update(cx, |w, cx| {
                            if let Some(f) = &mut w.secrets.form {
                                f.own = own;
                                f.pass.update(cx, |i, cx| {
                                    i.set_placeholder(
                                        if own {
                                            "4 random words are strong"
                                        } else {
                                            "Main password"
                                        },
                                        window,
                                        cx,
                                    )
                                });
                                cx.notify()
                            }
                        })
                        .ok();
                    },
                ));
            }
            body = body.child(div().h(px(20.)));
        }
        let pair = form.setup || form.own;
        if pair || !main {
            body = body
                .child(label(if form.own {
                    "Password for this note"
                } else if form.setup {
                    "Password"
                } else {
                    "Main password"
                }))
                .child(field(
                    &form.pass,
                    true,
                    pair.then(|| form.again.clone()),
                    p,
                    window,
                    cx,
                ));
            if pair {
                let pass = form.pass.read(cx).value();
                let again = form.again.read(cx).value();
                let dark = p.paper.0 < 0x808080;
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
                } else if strong(&pass) {
                    ("Strong", ok)
                } else if zxcvbn::zxcvbn(&pass, &[]).score() == zxcvbn::Score::Three {
                    ("Almost. Add one more word", mid)
                } else {
                    ("Easy to guess. Add more words", p.rule)
                };
                let same = if again.is_empty() {
                    ""
                } else if again != pass {
                    "Not the same yet"
                } else if strong(&pass) {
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
                            .text_size(px(12.))
                            .text_color(fill(color))
                            .child(msg)
                            .child(action("suggest", p, "Suggest one", move |window, cx| {
                                me.update(cx, |w, cx| {
                                    if let Some(f) = &mut w.secrets.form {
                                        f.hint.update(cx, |i, cx| i.set_value("", window, cx));
                                        f.pass.update(cx, |i, cx| {
                                            i.set_value(suggest(), window, cx);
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
                    .child(field(&form.again, false, None, p, window, cx))
                    .child(
                        h_flex()
                            .justify_between()
                            .mt(px(7.))
                            .min_h(px(17.))
                            .text_size(px(12.))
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
                        .child(field(&form.hint, false, None, p, window, cx))
                        .child(
                            div()
                                .mt(px(7.))
                                .text_size(px(12.))
                                .text_color(fill(if valid { p.muted } else { p.rule }))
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
        if form.setup {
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
                color: Some(fill(p.ink)),
                font_weight: Some(MEDIUM),
                ..Default::default()
            };
            body = body.child(
                div()
                    .border_t_1()
                    .border_color(fill(p.hairline))
                    .pt(px(14.))
                    .mb(px(18.))
                    .line_height(px(20.))
                    .text_color(fill(p.muted))
                    .child(
                        gpui_kit::StyledText::new(warning)
                            .with_highlights([(0..first.len(), emphasis)]),
                    ),
            );
            if self
                .vault
                .read(cx)
                .files
                .iter()
                .any(rnote_core::is_sealed_path)
            {
                body = body.child(
                    div()
                        .mb(px(18.))
                        .text_color(fill(p.rule))
                        .child("Existing secret notes still need their original passwords."),
                );
            }
        }
        let me = cx.weak_entity();
        let cancel = me.clone();
        body = body
            .when_some(form.error, |d, msg| {
                d.child(div().text_color(fill(p.rule)).mb(px(12.)).child(msg))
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

impl Form {
    fn ready(&self, main: bool, cx: &App) -> bool {
        let name = self.name.read(cx).value();
        let pass = self.pass.read(cx).value();
        !self.busy
            && sidebar::tree::renamed_path("new.md", &name).is_some()
            && if self.setup || self.own {
                valid_hint(&pass, &self.hint.read(cx).value())
                    && strong(&pass)
                    && pass == self.again.read(cx).value()
            } else {
                main || !pass.is_empty()
            }
    }
}

impl Workspace {
    fn create_secret(&mut self, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        if v.config.lock_after_ms.is_none() {
            return;
        }
        let root = PathBuf::from(&v.path);
        let held = self.secrets.main(&root);
        let Some(f) = self
            .secrets
            .form
            .as_mut()
            .filter(|f| f.ready(held.is_some(), cx))
        else {
            return;
        };
        let Some(name) = sidebar::tree::renamed_path("new.md", &f.name.read(cx).value()) else {
            return;
        };
        let path = format!("{name}.enc");
        if v.has_note(&path) {
            f.error = Some("That name is in use.");
            cx.notify();
            return;
        }
        let id = f.name.entity_id();
        let pane = self.layout.focused;
        let clue = f.hint.read(cx).value().to_string();
        let hint_root = root.clone();
        let (setup, own) = (f.setup, f.own);
        let check = f.check.clone();
        let password = if setup || own { None } else { held }
            .unwrap_or_else(|| f.pass.read(cx).value().to_string().into());
        f.busy = true;
        f.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let main = if setup {
                Some(MainPassword::prepare(password.clone())?)
            } else if own {
                if MainPassword::verify(&root, password.clone()).is_some() {
                    return Err("Choose a password different from your main password.");
                }
                None
            } else {
                let Some(check) = check else { return Ok(None) };
                match MainPassword::checked(check, password.clone()) {
                    Ok(main) => Some(main),
                    Err(rnote_seal::Error::WrongPassphrase) => {
                        return Err("That is not the password. Try again.");
                    }
                    Err(_) => return Ok(None),
                }
            };
            let armor = if !setup && let Some(main) = &main {
                main.seal_new(&root, "")?
            } else {
                serial(|| seal("", &password)).map_err(|_| "Could not encrypt the note.")?
            };
            Ok(Some((main, password, armor)))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let Ok(Some((made, password))) = this.update(cx, |w, cx| {
                if w.expire_secrets(cx) || w.vault.read(cx).config.lock_after_ms.is_none() {
                    return None;
                }
                let form = w
                    .secrets
                    .form
                    .as_mut()
                    .filter(|f| f.name.entity_id() == id)?;
                let (main, password, armor) = match result {
                    Ok(Some(x)) => x,
                    Ok(None) => {
                        form.setup = true;
                        form.error =
                            Some("Set up the main password again. The check file is damaged.");
                        form.busy = false;
                        cx.notify();
                        return None;
                    }
                    Err(msg) => {
                        form.error = Some(msg);
                        form.busy = false;
                        cx.notify();
                        return None;
                    }
                };
                if read_check(&hint_root) != form.check {
                    form.error = Some("The main password changed. Open this page again.");
                    form.busy = false;
                    cx.notify();
                    return None;
                }
                if setup && let Some(main) = &main {
                    if let Err(msg) = main.install(&hint_root) {
                        form.error = Some(msg);
                        form.busy = false;
                        cx.notify();
                        return None;
                    }
                    form.check = read_check(&hint_root);
                }
                if setup && set_hint(&hint_root, None, &clue).is_err() {
                    form.busy = false;
                    form.error = Some("Could not save the hint.");
                    form.setup = false;
                    w.secrets.main = main;
                    cx.notify();
                    return None;
                }
                if main.is_some() {
                    w.secrets.main = main;
                    form.setup = false
                }
                Some((
                    w.vault.update(cx, |v, cx| v.create(path, armor, cx)),
                    password,
                ))
            }) else {
                return;
            };
            let made = made.await;
            let hint_failed = own
                && made
                    .as_deref()
                    .is_some_and(|path| set_hint(&hint_root, Some(path), &clue).is_err());
            this.update(cx, |w, cx| {
                if w.expire_secrets(cx) {
                    return;
                }
                let Some(f) = w.secrets.form.as_mut().filter(|f| f.name.entity_id() == id) else {
                    return;
                };
                let Some(path) = made else {
                    f.busy = false;
                    f.error = Some("Could not create the note. Try again.");
                    cx.notify();
                    return;
                };
                if hint_failed {
                    w.set_notice("Could not save the hint.".into(), cx)
                }
                w.close_tab_in(pane, NEW, cx);
                w.open_note(&path, cx);
                w.secrets.created = Some(((w.layout.focused, path), password));
            })
            .ok();
        })
        .detach();
    }
}

fn strong(pass: &str) -> bool {
    !pass.is_empty() && zxcvbn::zxcvbn(pass, &[]).score() == zxcvbn::Score::Four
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

#[test]
fn a_suggestion_has_five_words_and_a_common_password_fails() {
    assert!(!strong("passwordpasswordpassword"));
    assert!(strong("cedar-orbit-biscuit-meadow"));
    let phrase = suggest();
    assert_eq!(phrase.split('-').count(), 5);
    assert!(strong(&phrase));
}

#[cfg(target_os = "macos")]
#[test]
fn secret_page_pictures() {
    use crate::{
        engine::Engine,
        shell::Shell,
        state::Saved,
        theme::{Mode, ThemeConfig},
        vault::EngineHandle,
    };
    let output = std::env::var_os("RNOTE_SECRET_SHOTS").map(PathBuf::from);
    for (theme, mode, palette) in [
        ("light", Mode::Light, Palette::LIGHT),
        ("dark", Mode::Dark, Palette::DARK),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().to_string_lossy().into_owned();
        let mut cx = gpui_kit::HeadlessAppContext::with_platform(
            Arc::new(gpui_apple::AppleTextSystem::new()),
            Arc::new(gpui_kit::assets::Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        let vault = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::fonts::register(cx);
            cx.set_global(Look {
                config: ThemeConfig {
                    mode,
                    ..Default::default()
                },
                dark_window: false,
                palette,
            });
            cx.set_global(Saved::load_from(root.path().into()));
            cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
            let vault = cx.new(|cx| {
                let mut v = Vault::bare(path.clone(), cx);
                v.config.lock_after_ms = Some(300000);
                v.files = Arc::new(
                    [
                        "Ideas.md",
                        "Reading list.md",
                        "Journal/April.md",
                        "Work/Plan.md",
                    ]
                    .iter()
                    .collect(),
                );
                v.took_save("Ideas.md", "Ideas".into());
                v
            });
            crate::vault::share(&vault, cx);
            vault
        });
        let win = cx
            .open_window(gpui_kit::size(px(1020.), px(740.)), |window, cx| {
                cx.new(|cx| Shell::new(Some(path), None, window, cx))
            })
            .unwrap();
        let ws = win
            .read_with(&cx, |s, _| s.workspace().unwrap().clone())
            .unwrap();
        let note = "Diary.md.enc";
        let pass = "cedar-orbit-biscuit-meadow";
        let armor=seal("Today was long, but good.\n\nI told nobody yet. I write it here first, because this page is only for me.",&pass.into()).unwrap();
        ws.update(&mut cx, |w, cx| {
            w.open_note("Ideas.md", cx);
            w.new_secret(cx)
        });
        for label in [
            "empty", "weak", "ready", "hint", "main", "own", "locked", "wrong", "other", "open",
        ] {
            cx.run_until_parked();
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
            win.update(&mut cx, |_, window, cx| {
                ws.update(cx, |w, cx| {
                    let set = |i: &Entity<InputState>,
                               value: &str,
                               window: &mut Window,
                               cx: &mut Context<Workspace>| {
                        i.update(cx, |i, cx| i.set_value(value.to_owned(), window, cx))
                    };
                    match label {
                        "empty" | "weak" | "ready" | "hint" | "main" | "own" => {
                            if label == "main" {
                                w.secrets.main =
                                    Some(MainPassword::setup(root.path(), pass.into()).unwrap());
                                vault.update(cx, |v, cx| {
                                    v.files = Arc::new(v.files.with_inserted(note));
                                    v.tree_rev += 1;
                                    v.took_save(note, armor.clone());
                                    cx.notify()
                                });
                            }
                            let f = w.secrets.form.as_mut().unwrap();
                            f.setup = !matches!(label, "main" | "own");
                            f.own = label == "own";
                            f.hint_open = label == "hint";
                            set(
                                &f.name,
                                if f.setup { "Diary" } else { "Therapy" },
                                window,
                                cx,
                            );
                            set(
                                &f.pass,
                                match label {
                                    "weak" => "password",
                                    "ready" | "hint" => pass,
                                    _ => "",
                                },
                                window,
                                cx,
                            );
                            set(
                                &f.again,
                                if matches!(label, "ready" | "hint") {
                                    pass
                                } else {
                                    ""
                                },
                                window,
                                cx,
                            );
                            if f.hint_open {
                                set(&f.hint, "the street, the dog and two more", window, cx)
                            }
                        }
                        "locked" => {
                            w.close_tab(cx);
                            w.lock(cx);
                            w.open_note(note, cx);
                        }
                        "wrong" => {
                            set_hint(root.path(), None, "the street, the dog and two more")
                                .unwrap();
                            let key = (w.layout.focused, note.into());
                            set(&w.secrets.prompts[&key].input, "wrongpassword", window, cx);
                            w.unlock(key, "wrongpassword".into(), false, window, cx);
                        }
                        "other" => {
                            let key = (w.layout.focused, note.into());
                            let prompt = w.secrets.prompts.get_mut(&key).unwrap();
                            set(&prompt.input, "", window, cx);
                            prompt.error = None;
                            w.secrets.main =
                                Some(MainPassword::setup(root.path(), "another".into()).unwrap());
                        }
                        "open" => w.unlock(
                            (w.layout.focused, note.into()),
                            pass.into(),
                            false,
                            window,
                            cx,
                        ),
                        _ => unreachable!(),
                    }
                    cx.notify();
                })
            })
            .unwrap();
            for _ in 0..2 {
                cx.run_until_parked();
                cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
            }
            let image = cx.capture_screenshot(win.into()).unwrap();
            assert!(image.width() > 0);
            if let Some(out) = &output {
                image
                    .save(out.join(format!("{theme}-{label}.png")))
                    .unwrap()
            }
        }
        assert!(ws.read_with(&cx, |w, _| w.is_unlocked(note)));
    }
}
