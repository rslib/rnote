//! The settings of `config.ts` that a person can change without code.

use rnote_core::VaultConfig;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Appearance,
    Notes,
    Secret,
    Agents,
    Keyboard,
    Scripts,
    Code,
    About,
}

impl Page {
    pub const ALL: [Page; 8] = [
        Self::Appearance,
        Self::Notes,
        Self::Secret,
        Self::Agents,
        Self::Keyboard,
        Self::Scripts,
        Self::Code,
        Self::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Notes => "Notes",
            Self::Secret => "Secret notes",
            Self::Agents => "Agents",
            Self::Keyboard => "Keyboard",
            Self::Scripts => "Scripts",
            Self::Code => "Configuration",
            Self::About => "About",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// On while the config has the call.
    Switch,
    /// `hint` shows in an empty field.
    Text { hint: &'static str },
    /// One of these, or another value that the config has.
    Choice(&'static [&'static str]),
    /// The folders of all calls together.
    Folders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    pub page: Page,
    /// The title over the group, empty for none.
    pub section: &'static str,
    pub name: &'static str,
    pub help: &'static str,
    /// More words that the search finds it by.
    pub words: &'static str,
    pub kind: Kind,
    /// The call with its field, such as `daily.dir`.
    pub path: &'static str,
    /// The value with no config, as the field shows it.
    pub default: &'static str,
}

pub const DAILY_DIR: &str = "daily.dir";
pub const DAILY_FORMAT: &str = "daily.format";
pub const DAILY_TEMPLATE: &str = "daily.template";
pub const TEMPLATES: &str = "templates";
pub const ATTACHMENTS: &str = "attachments";
pub const ENCRYPTION: &str = "encryption";
pub const PASSWORD: &str = "encryption.password";
pub const LOCK_AFTER: &str = "encryption.lockAfter";
pub const HIDE: &str = "hide";

const LOCK_TIMES: &[&str] = &[
    "1 minute",
    "5 minutes",
    "10 minutes",
    "30 minutes",
    "1 hour",
];

/// In the order that the pages show.
pub const SETTINGS: [Setting; 8] = [
    Setting {
        page: Page::Notes,
        section: "Daily note",
        name: "Folder",
        help: "Where a new daily note goes.",
        words: "journal diary directory path",
        kind: Kind::Text { hint: "" },
        path: DAILY_DIR,
        default: "daily",
    },
    Setting {
        page: Page::Notes,
        section: "Daily note",
        name: "Name",
        help: "YYYY is the year, MM the month and DD the day.",
        words: "date format file journal",
        kind: Kind::Text { hint: "" },
        path: DAILY_FORMAT,
        default: "YYYY-MM-DD",
    },
    Setting {
        page: Page::Notes,
        section: "Daily note",
        name: "Template",
        help: "The text that a new daily note starts with.",
        words: "journal start",
        kind: Kind::Text { hint: "None" },
        path: DAILY_TEMPLATE,
        default: "",
    },
    Setting {
        page: Page::Notes,
        section: "Files",
        name: "Templates",
        help: "The folder of your templates.",
        words: "directory path",
        kind: Kind::Text { hint: "" },
        path: TEMPLATES,
        default: "templates",
    },
    Setting {
        page: Page::Notes,
        section: "Files",
        name: "Attachments",
        help: "Where pictures and files go when you drop them in a note.",
        words: "images folder directory path paste",
        kind: Kind::Text { hint: "" },
        path: ATTACHMENTS,
        default: "attachments",
    },
    Setting {
        page: Page::Secret,
        section: "",
        name: "Secret notes",
        help: "Notes that only a password opens.",
        words: "encryption encrypt private lock",
        kind: Kind::Switch,
        path: ENCRYPTION,
        default: "",
    },
    Setting {
        page: Page::Secret,
        section: "",
        name: "Lock after",
        help: "Time without input. Sleep and a locked screen always lock.",
        words: "encryption idle timeout minutes",
        kind: Kind::Choice(LOCK_TIMES),
        path: LOCK_AFTER,
        default: "5 minutes",
    },
    Setting {
        page: Page::Agents,
        section: "What agents may do",
        name: "Hidden from agents",
        help: "Agents cannot see these folders.",
        words: "hide private rules",
        kind: Kind::Folders,
        path: HIDE,
        default: "",
    },
];

/// The setting at `path`.
pub fn setting(path: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.path == path)
}

impl Setting {
    /// The value as the field shows it. `None` for one that the field cannot show.
    pub fn show(&self, value: &Value) -> Option<String> {
        match (self.path, value) {
            (LOCK_AFTER, value) => match value {
                Value::String(text) => Some(text.clone()),
                Value::Number(_) => duration_ms(value).map(show_ms),
                _ => None,
            },
            (_, Value::String(text)) => Some(text.clone()),
            _ => None,
        }
    }

    /// `text` as the scripts take it, or why they do not.
    pub fn check(&self, text: &str) -> Result<String, String> {
        let text = text.trim();
        let mut config = VaultConfig::default();
        let Some(field) = field(&mut config, self.path) else {
            return Ok(text.into());
        };
        if text.is_empty() {
            return Ok(String::new());
        }
        *field = text.into();
        if config.normalize().is_err() {
            return Err(match self.path {
                DAILY_TEMPLATE => {
                    "The template must be a note in the vault, such as templates/Daily.md.".into()
                }
                DAILY_FORMAT => format!(
                    "{} must stay in the folder of the daily notes, such as {}.",
                    self.name, self.default
                ),
                _ => format!(
                    "{} must be a folder in the vault, such as {}.",
                    self.name, self.default
                ),
            });
        }
        Ok(self.in_use(&config).unwrap_or_default())
    }

    /// The value that the loaded scripts gave, as [`Setting::check`] gives it. `None` for a
    /// setting that is no plain text there.
    pub fn in_use(&self, config: &VaultConfig) -> Option<String> {
        match self.path {
            LOCK_AFTER => config.lock_after_ms.map(show_ms),
            path => field(&mut config.clone(), path).map(|text| text.clone()),
        }
    }

    /// `value` and the one that the loaded scripts gave are the same. A switch that is off has
    /// an empty value.
    pub fn agrees(&self, value: &str, config: &VaultConfig) -> bool {
        match self.path {
            ENCRYPTION => config.lock_after_ms.is_some() != value.is_empty(),
            LOCK_AFTER => match duration_ms(&Value::from(value)) {
                Some(ms) => config.lock_after_ms == Some(ms),
                // The scripts know more ways to write a time.
                None => true,
            },
            _ => self.check(value).ok() == self.in_use(config),
        }
    }

    /// `query` is in lower case.
    pub fn matches(&self, query: &str) -> bool {
        let all = [
            self.name,
            self.help,
            self.section,
            self.words,
            self.page.title(),
            self.path,
        ];
        all.iter().any(|text| text.to_lowercase().contains(query))
    }
}

fn field<'a>(config: &'a mut VaultConfig, path: &str) -> Option<&'a mut String> {
    Some(match path {
        DAILY_DIR => &mut config.daily_dir,
        DAILY_FORMAT => &mut config.daily_format,
        DAILY_TEMPLATE => config.daily_template.get_or_insert_default(),
        TEMPLATES => &mut config.templates_dir,
        ATTACHMENTS => &mut config.attachments_dir,
        _ => return None,
    })
}

const MINUTE_MS: u64 = 60_000;

/// The milliseconds of a time such as `"5 minutes"` or `300000`.
fn duration_ms(value: &Value) -> Option<u64> {
    let Some(text) = value.as_str() else {
        return value.as_f64().map(|ms| ms.round() as u64);
    };
    let (count, unit) = text.split_once(' ')?;
    let unit = match unit.trim_end_matches('s') {
        "second" => 1000,
        "minute" => MINUTE_MS,
        "hour" => 60 * MINUTE_MS,
        "day" => 24 * 60 * MINUTE_MS,
        _ => return None,
    };
    let count: f64 = count.parse().ok()?;
    Some((count * unit as f64).round() as u64)
}

fn show_ms(ms: u64) -> String {
    let (count, unit) = match ms {
        ms if ms % (60 * MINUTE_MS) == 0 => (ms / (60 * MINUTE_MS), "hour"),
        ms if ms % MINUTE_MS == 0 => (ms / MINUTE_MS, "minute"),
        ms => (ms / 1000, "second"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_default_is_the_one_of_a_vault_with_no_config() {
        let config = VaultConfig::default();
        for s in SETTINGS {
            if let Some(text) = s.in_use(&config) {
                assert_eq!(text, s.default, "{}", s.path);
            }
            assert_eq!(setting(s.path), Some(&s));
        }
    }

    #[test]
    fn a_text_is_checked_as_the_scripts_check_it() {
        let dir = setting(DAILY_DIR).unwrap();
        assert_eq!(dir.check(" Journal/ "), Ok("Journal".into()));
        assert_eq!(dir.check(""), Ok(String::new()));
        for bad in ["/etc", "../x", "./"] {
            assert_eq!(
                dir.check(bad),
                Err("Folder must be a folder in the vault, such as daily.".into()),
                "{bad}"
            );
        }
        let template = setting(DAILY_TEMPLATE).unwrap();
        assert!(template.check("/x.md").is_err());
        assert_eq!(template.check("t/Day.md"), Ok("t/Day.md".into()));
        let format = setting(DAILY_FORMAT).unwrap();
        assert_eq!(format.check("YYYY/MM-DD"), Ok("YYYY/MM-DD".into()));
        for bad in ["../x", "/YYYY", "YYYY/../../x"] {
            assert_eq!(
                format.check(bad),
                Err("Name must stay in the folder of the daily notes, such as YYYY-MM-DD.".into()),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_value_agrees_with_what_the_scripts_gave() {
        let config = VaultConfig {
            daily_dir: "Journal".into(),
            lock_after_ms: Some(600_000),
            ..VaultConfig::default()
        };
        let agrees = |path: &str, value: &str| setting(path).unwrap().agrees(value, &config);
        assert!(agrees(DAILY_DIR, "Journal/"));
        assert!(!agrees(DAILY_DIR, "daily"));
        assert!(agrees(DAILY_TEMPLATE, ""));
        assert!(agrees(ENCRYPTION, "on") && !agrees(ENCRYPTION, ""));
        assert!(agrees(LOCK_AFTER, "10 minutes"));
        assert!(!agrees(LOCK_AFTER, "5 minutes"));
        assert!(
            agrees(LOCK_AFTER, "PT10M"),
            "a form that only the scripts know"
        );
    }

    #[test]
    fn a_time_shows_in_words() {
        let lock = setting(LOCK_AFTER).unwrap();
        for (value, text) in [
            (json!("10 minutes"), Some("10 minutes")),
            (json!(300_000), Some("5 minutes")),
            (json!(3_600_000), Some("1 hour")),
            (json!(90_000), Some("90 seconds")),
            (json!([1]), None),
        ] {
            assert_eq!(lock.show(&value).as_deref(), text);
        }
    }

    #[test]
    fn the_search_reads_the_words_too() {
        let find = |query: &str| -> Vec<&str> {
            let found = SETTINGS.iter().filter(|s| s.matches(query));
            found.map(|s| s.path).collect()
        };
        assert_eq!(find("journal"), [DAILY_DIR, DAILY_FORMAT, DAILY_TEMPLATE]);
        assert_eq!(find("timeout"), [LOCK_AFTER]);
        assert_eq!(find("no such thing"), [""; 0]);
    }
}
