//! The commands that the vault's scripts want to run and what the user says about them.

use std::cell::Cell;

use rnote_client::script::theme::{ColorName, FontName, readable};
use rnote_client::script::{CommandAsk, ToScript};

use super::asks::settled;
use super::*;
use crate::style::home_short;

/// The card tells the length of a command that can be longer than its box, also in a
/// narrow window with large text.
const LONG: usize = 60;
const SHOWN_LINES: usize = 4;
const TEXT_PAD: f32 = 7.;
const TEXT_SPACE: f32 = 2. * (TEXT_PAD + 1.);

/// The commands that the user refused since the app started, by the root of the vault.
#[derive(Default)]
struct Refused(HashMap<PathBuf, Vec<rnote_core::Hash>>);

impl gpui_kit::Global for Refused {}

impl Workspace {
    /// Takes the command that waits now.
    pub(crate) fn take_command(&mut self, command: Option<CommandAsk>, cx: &mut Context<Self>) {
        if self.ext.command != command {
            self.ext.command = command;
            cx.notify();
        }
    }

    /// A program that starts again knows nothing of what the user refused.
    pub(super) fn tell_refused(&self, cx: &mut Context<Self>) {
        let root = self.vault_root(cx);
        if let Some(refused) = cx.default_global::<Refused>().0.get(&root).cloned() {
            self.tell(ToScript::CommandsRefused(refused));
        }
    }
}

#[derive(Clone)]
pub(crate) struct Approval {
    pub(crate) key: rnote_core::Hash,
    since: Rc<Cell<Option<Instant>>>,
}

impl Approval {
    pub(crate) fn new(key: rnote_core::Hash) -> Self {
        Self {
            key,
            since: Rc::default(),
        }
    }

    pub(crate) fn settled(&self, cx: &App) -> bool {
        self.since.get().is_some_and(|since| settled(since, cx))
    }

    pub(crate) fn buttons(&self) -> gpui_kit::Div {
        let shown = self.since.clone();
        let key = SharedString::from(self.key.to_string());
        h_flex().on_children_prepainted(move |all, window, cx| {
            if all.is_empty() {
                return;
            };
            // A moved button or a different question starts the wait again.
            window.with_global_id(key.clone().into(), |id, window| {
                window.with_element_state(id, |last: Option<(Vec<Bounds<Pixels>>, Instant)>, _| {
                    let since = last
                        .filter(|(old, _)| *old == all)
                        .map_or_else(|| cx.background_executor().now(), |(_, since)| since);
                    shown.set(Some(since));
                    ((), (all, since))
                })
            });
        })
    }

    pub(crate) fn text_height(line: f32, source: Option<&str>) -> f32 {
        let rows = source.map_or(SHOWN_LINES, |s| s.lines().take(SHOWN_LINES).count().max(1));
        line * rows as f32 + TEXT_SPACE
    }

    pub(crate) fn text(&self, text: String, p: Skin, height: f32) -> impl IntoElement {
        let line = p.sizes.ui(18.);
        let tall = Rc::new(Cell::new(false));
        let measured = tall.clone();
        let on_page = readable(ColorName::Text, p.text, p.page);
        div()
            .on_children_prepainted(move |children, _, _| {
                measured.set(
                    children
                        .first()
                        .is_some_and(|b| b.size.height > px(height - TEXT_SPACE)),
                );
            })
            .id(SharedString::from(self.key.to_string()))
            .debug_selector(|| "command-text".into())
            .w_full()
            .max_h(px(height))
            .overflow_scroll()
            .on_scroll(move |_, _, cx| {
                if tall.get() {
                    cx.stop_propagation();
                }
            })
            .px(px(10.))
            .py(px(TEXT_PAD))
            .rounded(px(p.sizes.corner(7.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.page))
            .text_color(fill(on_page))
            .font_family(FontName::Code.default_name())
            .text_size(px(p.sizes.ui(12.)))
            .line_height(px(line))
            .child(text)
    }
}

/// `text` with a code for each letter that nobody sees.
pub(super) fn seen(text: &str) -> String {
    escaped(text, false)
}

/// A `\` is doubled only where it could look like the start of a code.
pub(crate) fn escaped(text: &str, multiline: bool) -> String {
    let coded = |c: char| is_coded(c) && !(multiline && matches!(c, '\n' | '\t'));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '\\' {
            let after = rest.trim_start_matches('\\');
            let run = &rest[..rest.len() - after.len()];
            let line_end = multiline && after.starts_with("\r\n");
            let like_code = after.starts_with("u{")
                || !multiline && after.starts_with(['n', 'r', 't'])
                || !line_end && after.starts_with(coded);
            out.push_str(run);
            if like_code {
                out.push_str(run);
            }
            rest = after;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '\r' if multiline && rest.starts_with('\n') => {}
            '\r' if multiline => out.extend(c.escape_unicode()),
            '\t' if multiline => out.push_str("    "),
            c if coded(c) => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}

fn is_coded(c: char) -> bool {
    rnote_client::is_hidden_char(c) || c.is_whitespace() && c != ' '
}

/// The command with quotes, so the end of each argument is clear.
fn command_text(ask: &CommandAsk) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "_-+./:=@%,".contains(c);
    let quoted = |text: &String| {
        if !text.is_empty() && text.chars().all(is_plain) {
            return text.clone();
        }
        let mut out = String::from('"');
        for c in text.chars() {
            if matches!(c, '"' | '\\') || is_coded(c) {
                out.extend(c.escape_default());
            } else {
                out.push(c);
            }
        }
        out + "\""
    };
    let parts: Vec<_> = [&ask.program].into_iter().chain(&ask.args).collect();
    parts.into_iter().map(quoted).collect::<Vec<_>>().join(" ")
}

/// What the user must know before the answer.
fn terms(ask: &CommandAsk, length: usize, home: Option<&str>, password: bool) -> String {
    let folder = match home_short(&ask.folder, home) {
        folder if folder == "~" => "your home folder".into(),
        folder => format!("the folder {}", seen(&folder)),
    };
    let computer = match cfg!(target_os = "macos") {
        true => "this Mac",
        false => "this computer",
    };
    let long = match length > LONG {
        true => format!("The command has {length} characters, so make sure that you see its end. "),
        false => String::new(),
    };
    if password {
        return format!(
            "{long}rnote runs it when you open a secret note. It can do anything that you can do on {computer}. Allow it only if you wrote it yourself."
        );
    }
    format!(
        "{long}It runs in {folder} and can do anything that you can do on {computer}. If you \
         allow it, this exact command never asks again, and all scripts of this vault can run it \
         and read what it prints."
    )
}

impl Workspace {
    pub(super) fn command_card(&mut self, p: Skin, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.ext.shown_command = None;
        let source = self.vault.read(cx).remember.source_ask();
        let password = source.is_some();
        let ask = source.or_else(|| self.ext.command.clone())?;
        let text = command_text(&ask);
        let home = std::env::var("HOME").ok();
        let terms = terms(&ask, text.chars().count(), home.as_deref(), password);
        // A new command starts at its first line.
        let key = if password {
            ask.password_key()
        } else {
            ask.key()
        };
        self.ext.shown_command = Some(key);
        let card = Approval::new(key);
        let (for_yes, for_no) = (card.clone(), card.clone());
        let refused = ask.clone();
        // A theme of the vault must not hide what the user agrees to, so the fonts are fixed too.
        let on_page = readable(ColorName::Text, p.text, p.page);
        let on_popup = readable(ColorName::Text, p.text, p.popup);
        let muted = readable(ColorName::Muted, p.muted, p.popup);
        let command = card.text(text, p, Approval::text_height(p.sizes.ui(18.), None));
        let allow = div()
            .id("command-allow")
            .debug_selector(|| "command-allow".into())
            .flex_none()
            .h(px(28.))
            .px(px(11.))
            .flex()
            .items_center()
            .rounded(px(p.sizes.corner(7.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.page))
            .text_color(fill(on_page))
            .cursor_pointer()
            .hover(move |d| d.border_color(fill(p.muted)))
            .child("Always allow this command")
            .on_click(cx.listener(move |w, _, _, cx| {
                if for_yes.settled(cx) {
                    if password {
                        w.answer_password(&ask, true, cx);
                    } else {
                        w.allow_command(&ask, cx);
                    }
                }
            }));
        let refuse = div()
            .id("command-refuse")
            .debug_selector(|| "command-refuse".into())
            .flex_none()
            .cursor_pointer()
            .text_color(fill(muted))
            .hover(move |d| d.text_color(fill(on_popup)))
            .child(if password {
                "Type the password instead"
            } else {
                "Don't run"
            })
            .on_click(cx.listener(move |w, _, _, cx| {
                if for_no.settled(cx) {
                    if password {
                        w.answer_password(&refused, false, cx);
                    } else {
                        w.refuse_command(&refused, cx);
                    }
                }
            }));
        let card = v_flex()
            .font_family(crate::fonts::UI)
            .w_full()
            .flex_none()
            .px(px(TAB_PAD))
            .py(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(fill(p.line))
            .bg(fill(p.popup))
            .text_color(fill(on_popup))
            .child(div().font_weight(MEDIUM).child(if password {
                "This vault wants to get your main password with a command"
            } else {
                "A script wants to run a command"
            }))
            .child(command)
            .child(
                div()
                    .text_color(fill(muted))
                    .line_height(px(p.sizes.ui(18.)))
                    .child(terms),
            )
            .child(
                card.buttons()
                    .mt(px(3.))
                    .flex_wrap()
                    .gap(px(BANNER_GAP))
                    .items_center()
                    .child(allow)
                    .child(refuse),
            );
        Some(card.into_any_element())
    }
}

/// Only the buttons of the card call these. No action, script or agent does.
impl Workspace {
    /// Lets the scripts of this vault run `ask` from now on. `ask` is what the user saw, as
    /// another command can wait by now.
    pub(super) fn allow_command(&mut self, ask: &CommandAsk, cx: &mut Context<Self>) {
        // The trust can be gone since the card was drawn.
        if self.ext.command.as_ref() != Some(ask) {
            return;
        }
        let root = self.vault_root(cx);
        let key = ask.key();
        if let Err(e) = self.ext.command_trust.allow(&root, &key) {
            return self.set_notice(format!("Could not save the answer: {e}"), cx);
        }
        let done = match ask.by_user {
            true => "Allowed. Run it again.",
            false => "Allowed.",
        };
        self.set_notice(done.into(), cx);
        self.answered(ask, cx);
        self.tell_program(ToScript::CommandAllowed(key), cx);
    }

    /// `ask` asks no more until the app starts again.
    pub(super) fn refuse_command(&mut self, ask: &CommandAsk, cx: &mut Context<Self>) {
        let (root, key) = (self.vault_root(cx), ask.key());
        let refused = cx.default_global::<Refused>().0.entry(root).or_default();
        if !refused.contains(&key) {
            refused.push(key);
        }
        self.answered(ask, cx);
        self.each_window(cx, |w, cx| w.tell_refused(cx));
    }

    fn answered(&mut self, ask: &CommandAsk, cx: &mut Context<Self>) {
        self.each_window(cx, |w, cx| {
            if w.ext.command.as_ref() == Some(ask) {
                w.take_command(None, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(program: &str, args: &[&str]) -> CommandAsk {
        CommandAsk {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            folder: "/Users/me/Notes".into(),
            by_user: false,
        }
    }

    #[test]
    fn a_script_shows_a_lone_return_and_keeps_line_ends() {
        assert_eq!(escaped("a\r\nx\ry", true), "a\nx\\u{d}y");
    }

    #[test]
    fn two_texts_never_look_the_same() {
        let parts = [
            "\\", "n", "r", "t", "u{202e}", "\n", "\r", "\t", "\u{202e}", "\"", " ",
        ];
        let mut texts = vec![String::new()];
        for _ in 0..4 {
            let longer = texts
                .iter()
                .flat_map(|t| parts.iter().map(move |p| format!("{t}{p}")));
            texts = longer.chain(texts.iter().cloned()).collect();
            texts.sort();
            texts.dedup();
        }
        let shown = |show: &dyn Fn(&str) -> String| {
            let all: std::collections::HashSet<_> = texts.iter().map(|t| show(t)).collect();
            all.len()
        };
        assert_eq!(shown(&seen), texts.len());
        assert_eq!(shown(&|t| command_text(&ask("sh", &[t]))), texts.len());
        // A tab shows as spaces and a line end has one look, both on purpose.
        let of = |t: &str| escaped(t, true);
        let plain = |t: &str| t.replace("\r\n", "\n").replace('\t', "    ");
        let sources: std::collections::HashSet<_> = texts.iter().map(|t| plain(t)).collect();
        assert_eq!(shown(&of), sources.len());
        assert_eq!(of(r"\frac \rho \nabla"), r"\frac \rho \nabla");
    }

    #[test]
    fn the_card_shows_where_each_argument_ends_and_hides_no_letter() {
        assert_ne!(seen(r"\u{202e}"), seen("\u{202e}"));
        let lines = "x\n".repeat(11);
        let source = format!("{lines}\tlast\u{200b}");
        assert_eq!(seen("\tlast\u{200b}"), "\\tlast\\u{200b}");
        assert_eq!(
            escaped(&source, true),
            format!("{lines}    last\\u{{200b}}")
        );
        assert_eq!(seen(r"\frac"), r"\frac");

        let git = ask("/usr/bin/git", &["status", "--short"]);
        assert_eq!(command_text(&git), "/usr/bin/git status --short");
        assert_eq!(
            command_text(&ask("show", &["\\frac\tx"])),
            r#"show "\\frac\tx""#
        );
        let odd = ask(
            "/a b",
            &["", "a \"b\" \\u{202e}", "x\ny\u{202e}\u{a0}z", "a;b"],
        );
        assert_eq!(
            command_text(&odd),
            r#""/a b" "" "a \"b\" \\u{202e}" "x\ny\u{202e}\u{a0}z" "a;b""#
        );
    }

    #[test]
    fn the_card_tells_the_folder_and_the_length_of_a_long_command() {
        let mut git = ask("/usr/bin/git", &[]);
        let home = Some("/Users/me");
        assert!(terms(&git, 12, home, false).starts_with("It runs in the folder ~/Notes and can"));
        git.folder = "/Users/me".into();
        assert!(terms(&git, 12, home, false).starts_with("It runs in your home folder and can"));
        let long = terms(&git, 61, home, false);
        assert!(
            long.starts_with("The command has 61 characters, so make sure that you see its end. ")
        );
    }
}
