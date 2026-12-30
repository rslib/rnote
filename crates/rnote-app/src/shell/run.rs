//! What each command does in a window, and when it can.

use std::any::TypeId;
use std::path::Path;

use gpui_kit::{Action, Div};

use super::*;
use crate::actions::*;
use crate::commands::Toggle;
use crate::menus;
use crate::note_tabs::{is_note_tab, note_of};
use crate::settings_view::DOCS;
use crate::sidebar::tree;
use crate::workspace::is_note_path;
use rnote_client::script::ConfigScope;
use rnote_client::script::settings::Page;
use rnote_core::is_sealed_path;

const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
const ISSUES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues");

/// What a command must have that this window has.
struct Can(Vec<When>);

trait OnCommand {
    /// Handles `A` while it can run. The menu shows an item gray that nothing handles.
    fn on_command<A: Action>(
        self,
        can: &Can,
        run: impl Fn(&A, &mut Window, &mut App) + 'static,
    ) -> Self;
}

impl OnCommand for Div {
    fn on_command<A: Action>(
        self,
        can: &Can,
        run: impl Fn(&A, &mut Window, &mut App) + 'static,
    ) -> Self {
        let needs = commands::needs(TypeId::of::<A>());
        let runs = needs.is_empty() || needs.iter().any(|when| can.0.contains(when));
        self.when(runs, |root| root.on_action(run))
    }
}

impl Shell {
    pub(super) fn can(&self, when: When, cx: &App) -> bool {
        let Some(o) = &self.open else {
            return match when {
                When::Always => true,
                When::Close => self.settings.is_some(),
                _ => false,
            };
        };
        let (v, w) = (o.vault.read(cx), o.workspace.read(cx));
        let current = w.current();
        let encrypts = v.config.lock_after_ms.is_some();
        let sealed = current.is_some_and(|p| is_sealed_path(p) && !is_note_tab(p));
        let about = current.map(note_of);
        let note = current.is_some_and(|p| is_note_path(p) && !p.starts_with('@'));
        let unlocked = current.is_some_and(|p| w.is_unlocked(p));
        match when {
            When::Always | When::Vault => true,
            When::Close => {
                let has_tab = current.is_some() || w.pane_count() > 1;
                has_tab || self.settings.is_some() || self.finder.is_some()
            }
            When::Tab => current.is_some(),
            When::Tabs => w.tab_count() > 1,
            When::File => current.is_some_and(|p| v.files.contains(p)),
            When::Editor => note && w.focused_editor().is_some(),
            When::Note => {
                about.is_some_and(|p| is_sealed_path(p) || (is_note_path(p) && !p.starts_with('@')))
            }
            When::Suggestion => note && current.is_some_and(|p| !v.suggestions_for(p).is_empty()),
            When::Back => w.can_walk(Walk::Back),
            When::Forward => w.can_walk(Walk::Forward),
            When::Encryption => encrypts,
            When::Plain => encrypts && note,
            When::Unlocked => encrypts && sealed && unlocked,
            When::Secretable => encrypts && (note || unlocked),
            When::CanLock => v.can_lock(cx),
            When::Drawer => !w.ext_panels(PanelSide::Bottom).is_empty(),
            When::Skin => theme::has_skin(cx, v.path.as_ref()),
            When::Focus => false,
        }
    }

    /// What the commands can need that this window has.
    fn all_can(&self, cx: &App) -> Vec<When> {
        When::ALL.into_iter().filter(|w| self.can(*w, cx)).collect()
    }

    /// Tells the drawings of a skin which commands run.
    pub(super) fn sync_skin(&self, window: &Window, cx: &mut App) {
        let Some(o) = &self.open else { return };
        let drawn = o.workspace.read(cx).drawn.clone();
        if !drawn.read(cx).has_any(cx) {
            return;
        }
        let mut can = self.all_can(cx);
        // The commands of the editor go to what has the keyboard.
        let editor = o.workspace.read(cx).focused_editor();
        if editor.is_some_and(|editor| editor.focus_handle(cx).is_focused(window)) {
            can.push(When::Focus);
        }
        let files = o.vault.read(cx).files.clone();
        drawn.update(cx, |d, _| (d.can, d.files) = (can, files));
    }

    /// Shows this window in the menu bar when it is the one in front.
    pub(super) fn sync_menus(&self, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active() && cx.active_window().is_some() {
            return;
        }
        let ws = self.open.as_ref().map(|o| o.workspace.read(cx));
        let source = ws.is_some_and(|w| {
            w.focused_editor()
                .is_some_and(|editor| editor.read(cx).source_mode())
        });
        let on = [
            (
                Toggle::Sidebar,
                ws.is_some() && self.shows_sidebar(window, cx),
            ),
            (Toggle::RightPanel, self.right_panel_open),
            (Toggle::Source, source),
            (Toggle::NoSkin, theme::is_skin_off(cx)),
            (Toggle::FullScreen, window.is_fullscreen()),
        ];
        let shown = menus::Shown {
            recent: cx.global::<Saved>().app.recent.clone(),
            templates: self.templates.clone(),
            on: on.into_iter().filter(|t| t.1).map(|t| t.0).collect(),
        };
        menus::show(shown, cx);
    }

    /// Handles every command of the window that can run now.
    pub(super) fn with_commands(&self, root: Div, cx: &mut Context<Self>) -> Div {
        let can = Can(self.all_can(cx));
        root.on_command(&can, cx.listener(Self::on_open_vault))
            .on_command(&can, cx.listener(Self::on_open_recent))
            .on_command(
                &can,
                cx.listener(|this, _: &CloseVault, window, cx| {
                    if let Some(path) = this.vault_root(cx) {
                        this.close_vault(path.to_string_lossy().into_owned(), window, cx);
                    }
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &NewNote, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.new_note(cx));
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &ChangeMainPassword, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, Workspace::change_main);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &MakeSecret, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.make_secret(window, cx));
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &NotePassword, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, Workspace::note_password);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &NewSecretNote, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, Workspace::new_secret);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &LockSecretNotes, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, Workspace::lock_windows);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &ToggleSkin, window, cx| {
                    theme::turn_skin(!theme::is_skin_off(cx), cx);
                    this.sync_menus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &NewBoard, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.new_board(cx));
                }),
            )
            .on_command(&can, cx.listener(Self::on_import_board))
            .on_command(
                &can,
                cx.listener(|this, _: &CloseTab, window, cx| {
                    if this.settings.is_some() {
                        this.close_finder(window, cx);
                        return this.leave_settings(window, cx);
                    }
                    this.close_finder(window, cx);
                    if this.flame().is_some() {
                        return this.close_flame(window, cx);
                    }
                    this.with_workspace(cx, |w, cx| w.close_tab(cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &GoBack, window, cx| {
                    this.show_notes(window, cx);
                    let mut moved = false;
                    this.with_workspace(cx, |w, cx| {
                        w.walk(Walk::Back, cx);
                        moved = w.focus_note;
                    });
                    if moved {
                        this.restore_focus(window, cx);
                    }
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &GoForward, window, cx| {
                    this.show_notes(window, cx);
                    let mut moved = false;
                    this.with_workspace(cx, |w, cx| {
                        w.walk(Walk::Forward, cx);
                        moved = w.focus_note;
                    });
                    if moved {
                        this.restore_focus(window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                |_, window, cx| window.dispatch_action(Box::new(GoBack), cx),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                |_, window, cx| window.dispatch_action(Box::new(GoForward), cx),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &SplitRight, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| {
                        w.split(Axis::Row, cx);
                    });
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &SplitDown, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| {
                        w.split(Axis::Column, cx);
                    });
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &FocusLeft, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.move_focus(Dir::Left, cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &FocusRight, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.move_focus(Dir::Right, cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &FocusUp, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.move_focus(Dir::Up, cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &FocusDown, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.move_focus(Dir::Down, cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, a: &SelectTab, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.select_tab(a.0, cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(&can, cx.listener(Self::on_move_tab))
            .on_command(
                &can,
                cx.listener(|this, _: &OpenFinder, window, cx| {
                    this.open_finder(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &OpenTasks, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| {
                        w.open_note(crate::tasks_view::TasksKind::Today.path(), cx);
                    });
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &OpenGraph, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.open_note(GRAPH_PATH, cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &OpenHistory, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.open_current_history(cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &OpenPages, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.open_current_pages(cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ApplyHeldEdit, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.apply_held_suggestion(cx));
                this.restore_focus(window, cx);
            }))
            .on_command(
                &can,
                cx.listener(|this, _: &ToggleSidebar, window, cx| {
                    this.show_notes(window, cx);
                    this.toggle_sidebar(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &ToggleVaultRail, window, cx| {
                    this.show_notes(window, cx);
                    this.vault_rail_override = Some(!this.vault_rail_visible(cx));
                    this.sync_panel_state(window, cx);
                    cx.notify();
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &ToggleSourceMode, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.toggle_source_mode(cx));
                    this.sync_menus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &OpenDailyNote, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.open_daily_note(window, cx));
                }),
            )
            .on_command(&can, cx.listener(Self::on_insert_template))
            .on_command(&can, cx.listener(Self::on_open_search))
            .on_command(
                &can,
                cx.listener(|this, _: &ToggleRightPanel, window, cx| {
                    this.show_notes(window, cx);
                    this.right_panel_open = !this.right_panel_open;
                    if !this.right_panel_open {
                        this.restore_focus(window, cx);
                    }
                    this.sync_panel_state(window, cx);
                    cx.notify();
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &ToggleBottomPanel, window, cx| {
                    this.show_notes(window, cx);
                    let open = !this.bottom_panel_open;
                    this.set_bottom_panel(open, window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, a: &OpenExtPane, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.open_ext_pane(&a.0, None, cx));
                }),
            )
            .on_command(&can, cx.listener(Self::on_focus_sidebar))
            .on_command(&can, cx.listener(Self::on_focus_editor))
            .on_command(&can, cx.listener(Self::on_focus_right_panel))
            .on_command(
                &can,
                cx.listener(|this, _: &OpenVaultConfig, window, cx| {
                    this.show_settings(window, cx, |view, window, cx| {
                        view.go_to_code(ConfigScope::Vault, None, window, cx);
                    });
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &CheckUpdates, window, cx| {
                    this.show_settings(window, cx, |view, window, cx| {
                        view.go_to(Page::About, window, cx);
                    });
                    crate::updates::check(cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &ToggleSettings, window, cx| {
                    this.toggle_settings(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &RefreshPaperNotes, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.refresh_paper_notes(cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &CopyPaperPdf, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.copy_paper_pdf(cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &ReloadExtensions, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.reload_extensions(cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &TrustVaultNetwork, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| {
                        w.trust_vault_network(cx);
                    });
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &UntrustVaultNetwork, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| {
                        w.untrust_vault_network(cx);
                    });
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &AllowVaultCode, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.allow_vault_code(true, cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &RevokeVaultCode, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| {
                        w.revoke_vault_code(cx);
                    });
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, a: &RunExtCommand, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.run_ext_command(a.0.clone(), cx));
                    this.restore_focus(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &NewWindow, window, cx| {
                    this.new_window(window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|_, _: &CloseWindow, window, cx| {
                    let me = cx.weak_entity();
                    window.defer(cx, move |window, cx| {
                        if may_close(&me, window, cx) {
                            window.remove_window();
                        }
                    });
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, a: &NewFromTemplate, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, |w, cx| w.new_from_template(&a.0, window, cx));
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &RenameFile, window, cx| {
                    this.show_notes(window, cx);
                    let is_there =
                        |sidebar: &mut Sidebar, path: &str, cx: &mut Context<Sidebar>| {
                            sidebar.finds_row(path, cx)
                        };
                    let Some(is_there) = this.with_file(cx, is_there) else {
                        return;
                    };
                    if !is_there {
                        let why = "rnote cannot rename a file in the attachments folder.";
                        return this.tell(why.into(), cx);
                    }
                    this.reveal_sidebar(window, cx);
                    this.with_file(cx, |sidebar, path, cx| sidebar.rename(path, window, cx));
                }),
            )
            .on_command(&can, cx.listener(Self::on_move_file))
            .on_command(
                &can,
                cx.listener(|this, _: &ShowInFinder, _, cx| {
                    if let (Some(root), Some(path)) = (this.vault_root(cx), this.current_file(cx)) {
                        cx.reveal_path(&root.join(path));
                    }
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &TrashFile, window, cx| {
                    this.show_notes(window, cx);
                    this.with_file(cx, |sidebar, path, cx| sidebar.ask_delete(path, window, cx));
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &NextTab, window, cx| {
                    this.step_tab(true, window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &PreviousTab, window, cx| {
                    this.step_tab(false, window, cx);
                }),
            )
            .on_command(
                &can,
                cx.listener(|this, _: &KeyboardShortcuts, window, cx| {
                    this.show_settings(window, cx, |view, window, cx| {
                        view.go_to(Page::Keyboard, window, cx);
                    });
                }),
            )
            .on_command(&can, |_: &MinimizeWindow, window, _| {
                window.minimize_window()
            })
            .on_command(&can, |_: &ZoomWindow, window, _| window.zoom_window())
            .on_command(&can, |_: &ToggleFullScreen, window, _| {
                window.toggle_fullscreen()
            })
    }

    /// Opens the vault of this window in a new one.
    fn new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let display = window.display(cx);
        let bounds = moved_bounds(window.bounds(), display.as_ref().map(|d| d.bounds()));
        let vault = self.open.as_ref().map(|o| o.vault.read(cx).path.clone());
        let opening = open_shell(bounds, display.map(|d| d.id()), vault, None, cx);
        cx.spawn(async move |this, cx| {
            if let Err(e) = opening.await {
                this.update(cx, |this, cx| {
                    this.tell(format!("Cannot open a new window: {e}"), cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn step_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        self.with_workspace(cx, |w, cx| w.step_tab(forward, cx));
        self.restore_focus(window, cx);
    }

    /// The file of the open tab, as a vault path.
    fn current_file(&self, cx: &App) -> Option<String> {
        if !self.can(When::File, cx) {
            return None;
        }
        self.workspace()?.read(cx).current().map(str::to_string)
    }

    fn with_file<R>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Sidebar, &str, &mut Context<Sidebar>) -> R,
    ) -> Option<R> {
        let (path, o) = (self.current_file(cx)?, self.open.as_ref()?);
        Some(o.sidebar.update(cx, |sidebar, cx| f(sidebar, &path, cx)))
    }

    /// Asks for a folder of the vault and moves the file of the open tab there.
    fn on_move_file(&mut self, _: &MoveFile, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        let (Some(root), Some(path)) = (self.vault_root(cx), self.current_file(cx)) else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Move".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(folders))) = picked.await else {
                return;
            };
            let to = folders.first().and_then(|to| moved_to(&root, to, &path));
            this.update(cx, |this, cx| {
                if this.vault_root(cx).as_ref() != Some(&root) {
                    return;
                }
                match (to, &this.open) {
                    (Some(to), Some(o)) => {
                        o.vault.update(cx, |v, cx| v.rename_note(&path, &to, cx));
                    }
                    _ => this.tell("Pick a folder in this vault.".into(), cx),
                }
            })
            .ok();
        })
        .detach();
    }
}

/// The path of `file` in `folder`, or none when `folder` is not in the vault at `root`.
fn moved_to(root: &Path, folder: &Path, file: &str) -> Option<String> {
    let real = |p: &Path| vault::real_path(p.to_str()?).map(PathBuf::from);
    let folder = real(folder)?;
    let inside = folder.strip_prefix(real(root)?).ok()?;
    let parts: Option<Vec<&str>> = inside.iter().map(|part| part.to_str()).collect();
    let mut parts = parts?;
    if parts.iter().any(|part| part.starts_with('.')) {
        return None;
    }
    parts.push(tree::file_name(file));
    Some(parts.join("/"))
}

/// The files of text in the templates folder of `vault`. A disk of macOS ignores case, so this does.
pub(super) fn templates(vault: &Vault) -> Vec<String> {
    let dir = format!("{}/", vault.config.templates_dir.trim_matches('/'));
    let in_dir = |p: &str| {
        p.get(..dir.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(&dir))
    };
    let files = vault.files.iter().filter(|p| in_dir(p));
    let texts = files.filter(|p| vault::is_template_path(p));
    let mut found: Vec<String> = texts.map(str::to_string).collect();
    found.sort();
    found
}

/// Handles the commands that need no window. A window handles them first.
pub fn on_actions(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| quit(cx));
    cx.on_action(|_: &NewWindow, cx| {
        let newest = cx.global::<Saved>().app.recent.clone();
        open_apart(newest.iter().find_map(|p| vault::real_path(p)), cx);
    });
    cx.on_action(|a: &OpenRecent, cx| {
        if let Some(path) = cx.global::<Saved>().app.recent.get(a.0).cloned() {
            open_apart(Some(path), cx);
        }
    });
    cx.on_action(|_: &OpenVault, cx| {
        let picked = ask_vault(cx);
        cx.spawn(async move |cx| {
            if let Some(path) = picked.await {
                cx.update(|cx| open_apart(Some(path), cx));
            }
        })
        .detach();
    });
    cx.on_action(|_: &BiggerText, cx| theme::step_text(1.0, cx));
    cx.on_action(|_: &SmallerText, cx| theme::step_text(-1.0, cx));
    cx.on_action(|_: &ActualSize, cx| theme::reset_text(cx));
    cx.on_action(|_: &OpenHelp, cx| cx.open_url(DOCS));
    cx.on_action(|_: &WhatsNew, cx| cx.open_url(RELEASES));
    cx.on_action(|_: &ReportProblem, cx| cx.open_url(ISSUES));
    #[cfg(target_os = "macos")]
    menus::on_actions(cx);
}

/// Opens `vault` in a window of its own.
fn open_apart(vault: Option<String>, cx: &mut App) {
    let bounds = fresh_bounds(FRESH_SIZE, cx);
    let opening = open_shell(bounds, None, vault, None, cx);
    cx.spawn(async move |_| {
        if let Err(e) = opening.await {
            eprintln!("rnote: cannot open a window: {e}");
        }
    })
    .detach();
}

#[cfg(test)]
mod tests;
