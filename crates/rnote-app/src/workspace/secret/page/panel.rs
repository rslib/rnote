use super::*;

impl Workspace {
    pub(in crate::workspace::secret) fn dismiss_panel(&mut self, cx: &mut Context<Self>) {
        self.secrets.panel = None;
        self.secrets.form = None;
        self.secrets.setup_check = None;
        self.secrets.checking = None;
        self.focus_note = true;
        cx.notify();
    }

    pub(crate) fn note_password(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current().map(str::to_owned) else {
            return;
        };
        if self.vault.read(cx).config.lock_after_ms.is_none()
            || !(is_note_path(&path) || self.is_unlocked(&path))
        {
            return;
        }
        if self.secrets.rotation.is_some() || self.layout.paths().contains(&NEW) {
            self.set_notice("Close the password page first.".into(), cx);
            return;
        }
        if self.secrets.panel.is_some() {
            self.dismiss_panel(cx);
            return;
        }
        self.secrets.form = None;
        self.secrets.setup_check = None;
        self.secrets.panel = Some((self.layout.focused, path));
        self.load_check(true, cx);
        self.focus_note = true;
        cx.notify();
    }

    pub(in crate::workspace) fn with_note_lock(
        &mut self,
        body: AnyElement,
        v: &PaneView,
        p: Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut page = div().relative().flex_1().min_h_0().child(body);
        let Some(path) = v.tabs.get(v.active) else {
            return page;
        };
        let vault = self.vault.read(cx);
        if vault.config.lock_after_ms.is_none()
            || !(self.secret_open(v)
                || is_note_path(path) && matches!(v.body, Some(NoteBody::Text(..))))
        {
            return page;
        }
        let me = cx.weak_entity();
        let pane = v.id;
        if self.secrets.panel.is_none()
            && self
                .secrets
                .offered()
                .is_some_and(|(key, _)| key.0 == pane && key.1 == *path)
        {
            page = v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .child(self.move_offer(p, cx))
                .child(page);
        }
        let open = self
            .secrets
            .panel
            .as_ref()
            .is_some_and(|k| k.0 == pane && k.1 == *path);
        page = page.child(div().absolute().top(px(7.)).right(px(14.)).child(action(
            "note-lock",
            p,
            div().p_2().child(lock_icon(false, p)),
            move |_, cx| {
                me.update(cx, |w, cx| {
                    w.focus_pane(pane, cx);
                    w.note_password(cx)
                })
                .ok();
            },
        )));
        if open {
            let panel = self.creation_page(v, p, window, cx);
            page = page.child(
                div()
                    .absolute()
                    .right(px(12.))
                    .top(px(38.))
                    .bottom(px(10.))
                    .w(px(318.))
                    .max_w_full()
                    .child(panel),
            );
        }
        page
    }

    pub(super) fn panel_head(&self, p: Skin, cx: &Context<Self>) -> Div {
        let secret = self.current().is_some_and(rnote_core::is_sealed_path);
        let mut choices = h_flex()
            .w_full()
            .rounded(px(p.sizes.corner(7.)))
            .bg(tint(p.text, 0.07))
            .p(px(3.));
        for (own, title) in [(false, "Main password"), (true, "Its own password")] {
            let selected = self.secrets.form.as_ref().is_some_and(|f| f.own == own);
            let me = cx.weak_entity();
            choices = choices.child(
                action(
                    if own { "own" } else { "main" },
                    p,
                    title,
                    move |window, cx| {
                        me.update(cx, |w, cx| {
                            if let Some(f) = &mut w.secrets.form
                                && !f.busy
                                && f.own != own
                            {
                                f.own = own;
                                f.error = None;
                                for i in [&f.pass, &f.again, &f.hint] {
                                    i.update(cx, |i, cx| i.set_value("", window, cx));
                                }
                                f.pass.update(cx, |i, cx| {
                                    i.set_masked(true, window, cx);
                                    i.set_placeholder(
                                        if own || f.setup {
                                            "4 random words"
                                        } else {
                                            "Main password"
                                        },
                                        window,
                                        cx,
                                    );
                                    i.focus(window, cx)
                                });
                                f.again.update(cx, |i, cx| i.set_masked(true, window, cx));
                                cx.notify();
                            }
                        })
                        .ok();
                    },
                )
                .flex_1()
                .py(px(6.))
                .text_center()
                .rounded(px(p.sizes.corner(5.)))
                .when(selected, |d| d.bg(fill(p.page)).text_color(fill(p.text))),
            );
        }
        v_flex()
            .gap(px(6.))
            .child(div().font_weight(MEDIUM).child(if secret {
                "Change note password"
            } else {
                "Lock this note"
            }))
            .child(div().text_color(fill(p.muted)).child(if secret {
                "Older versions still use the old password."
            } else {
                "Only the name stays visible."
            }))
            .child(choices.mt(px(6.)).mb(px(10.)))
    }

    pub(super) fn panel_footer(
        &self,
        mut body: Div,
        p: Skin,
        main: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(f) = self.secrets.form.as_ref() else {
            return body.into_any_element();
        };
        let me = cx.weak_entity();
        let close = me.clone();
        let esc = me.clone();
        if let Some(error) = f.error {
            body = body.child(div().text_color(fill(p.error)).child(error));
        }
        let secret = self.current().is_some_and(rnote_core::is_sealed_path);
        if secret {
            let me = me.clone();
            body = body.child(action(
                "purge",
                p,
                h_flex()
                    .gap(px(7.))
                    .child(
                        div()
                            .size(px(13.))
                            .border_1()
                            .border_color(fill(p.muted))
                            .rounded(px(p.sizes.corner(3.)))
                            .when(f.purge, |d| d.bg(fill(p.text))),
                    )
                    .child("Delete older versions on this device"),
                move |_, cx| {
                    me.update(cx, |w, cx| {
                        if let Some(f) = &mut w.secrets.form
                            && !f.busy
                        {
                            f.purge = !f.purge;
                            cx.notify();
                        }
                    })
                    .ok();
                },
            ));
        }
        let ready = f.password_ready(main, cx);
        body = body
            .child(button(
                if f.busy {
                    "Saving..."
                } else if secret {
                    "Change password"
                } else {
                    "Lock note"
                },
                p,
                ready,
                move |_, cx| {
                    me.update(cx, |w, cx| w.create_secret(cx)).ok();
                },
            ))
            .child(
                div()
                    .text_size(px(p.sizes.ui(12.)))
                    .text_color(fill(p.muted))
                    .child("Old copies in Trash, git and backups stay readable."),
            )
            .when(!f.busy, |d| {
                d.child(action("cancel", p, "Cancel", move |_, cx| {
                    close.update(cx, |w, cx| w.dismiss_panel(cx)).ok();
                }))
            });
        v_flex()
            .id("lock-panel")
            .max_h_full()
            .overflow_y_scroll()
            .occlude()
            .bg(fill(p.page))
            .border_1()
            .border_color(fill(p.line))
            .rounded(px(p.sizes.corner(9.)))
            .shadow_md()
            .p(px(16.))
            .text_size(px(p.sizes.ui(13.)))
            .line_height(px(p.sizes.ui(18.)))
            .text_color(fill(p.text))
            .child(body.flex_none())
            .capture_key_down(move |e, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    esc.update(cx, |w, cx| {
                        if !w.secrets.form.as_ref().is_some_and(|f| f.busy) {
                            w.dismiss_panel(cx);
                        }
                    })
                    .ok();
                }
            })
            .into_any_element()
    }
}
