//! The theme that a scope uses: the defaults, the file for all vaults, the one of the vault and
//! what code gives. The settings of the app and the engine both read it here.

use super::*;
use crate::script::ConfigScope;
use crate::script::config_edit::Current;

/// Who gives a value in a scope.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// The default, or the file for all vaults under a vault.
    Below,
    Own,
    /// Code, in the file of this scope and in the line when it is known.
    Code(ConfigScope, Option<usize>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct InUse {
    pub values: ThemeValues,
    pub sources: Vec<(Part, Source)>,
}

impl InUse {
    /// The values in `scope`. `said` tells what a file says about a path, or `None` when it has
    /// settings that the reader cannot see. `given` has the values that code sets. `without`
    /// leaves out what the file of the scope says about it.
    pub fn read(
        scope: ConfigScope,
        without: Option<Part>,
        given: Option<&ThemeValues>,
        said: impl Fn(ConfigScope, &str) -> Option<Current>,
    ) -> Self {
        let mut values = ThemeValues::default();
        let mut sources: Vec<(Part, Source)> = Part::all().map(|p| (p, Source::Below)).collect();
        for file in [ConfigScope::Global, ConfigScope::Vault] {
            let is_own = file == scope;
            if !is_own && scope == ConfigScope::Global {
                continue;
            }
            let drops_colors = file == ConfigScope::Vault
                && without != Some(Part::Base)
                && match said(file, &Part::Base.path()) {
                    Some(Current::Unset) => false,
                    Some(Current::Plain { value, .. }) => base(&value).is_some(),
                    _ => true,
                };
            // A base of a vault drops the colors of the file for all vaults.
            if drops_colors {
                for (part, source) in &mut sources {
                    if matches!(part, Part::Color { .. }) {
                        values.put(*part, None).ok();
                        *source = Source::Below;
                    }
                }
            }
            for (part, source) in &mut sources {
                match said(file, &part.path()) {
                    _ if is_own && without == Some(*part) => {}
                    Some(Current::Unset) => {}
                    Some(Current::Plain { value, .. }) => {
                        // A wrong value counts as none, and the notice of the load says it.
                        values.put(*part, Some(&value)).ok();
                        *source = if is_own { Source::Own } else { Source::Below };
                    }
                    code => {
                        let line = match code {
                            Some(Current::Code { line }) => Some(line),
                            _ => None,
                        };
                        *source = Source::Code(file, line);
                    }
                }
            }
        }
        for (part, source) in &sources {
            let from_code = matches!(source, Source::Code(..));
            // The vault can have its own value over the one of the file that shows.
            let is_hidden = scope == ConfigScope::Global
                && said(ConfigScope::Vault, &part.path()) != Some(Current::Unset);
            if from_code && !is_hidden {
                let value = given.and_then(|given| given.get(*part));
                values.put(*part, value.as_ref()).ok();
            }
        }
        Self { values, sources }
    }

    /// Takes each value that the loaded scripts gave and the files do not say. `skips` is true
    /// for a part whose difference has another reason.
    pub fn follow(
        &mut self,
        scope: ConfigScope,
        given: &ThemeValues,
        skips: impl Fn(Part, &ThemeValues) -> bool,
    ) {
        for (part, source) in &mut self.sources {
            let value = given.get(*part);
            let is_same = value == self.values.get(*part) || skips(*part, &self.values);
            if !matches!(source, Source::Code(..)) && !is_same {
                self.values.put(*part, value.as_ref()).ok();
                *source = Source::Code(scope, None);
            }
        }
    }

    pub fn source(&self, part: Part) -> Source {
        let found = self.sources.iter().find(|(p, _)| *p == part);
        found.map_or(Source::Below, |(_, source)| *source)
    }

    pub fn is_by_code(&self, part: Part) -> bool {
        matches!(self.source(part), Source::Code(..))
    }
}

impl ThemeValues {
    /// The values of a theme function that ran once for each mode.
    pub fn of_modes(light: ThemeValues, dark: ThemeValues) -> ThemeValues {
        let mut out = light;
        out.dark = dark.dark;
        if out.base() != dark.base() {
            // One theme has one base, so the main colors of the other one become set.
            for (name, color) in MAIN.into_iter().zip(dark.base().main(true)) {
                out.dark[name as usize].get_or_insert(color);
            }
        }
        out
    }
}

/// The default colors by name, as the function of `theme` reads them.
pub fn default_palette(dark: bool) -> Value {
    let colors = ThemeValues::default().colors(dark);
    let names = TABLE.iter().filter_map(|s| match s.kind {
        Kind::Color(name, _) => Some((s.name.into(), colors[name as usize].hex().into())),
        _ => None,
    });
    Value::Object(names.collect())
}

#[cfg(test)]
mod tests;
