//! The requests about the settings: agents read and suggest, and the app answers for the owner.

use std::time::Instant;

use rnote_client::script::theme::{ThemeRun, ThemeValues, check_size, default_palette};
use rnote_client::script::{Script as Scripts, read_global_config, read_vault_config};

use super::*;
use crate::settings::{Facts, check_asked, check_names, told};

impl Engine {
    pub(super) async fn settings(
        self: &Arc<Self>,
        req: Request,
        keyed: bool,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let slot = self.slot(req.vault.as_deref()).await?;
        let guard = slot.enter(&self.stopping).await?;
        match (req.op, req.agent) {
            (Op::SettingsRead { names }, Some(agent)) => {
                check_asked(&names)?;
                let busy = slot.gate_of_agents.ready(&slot.script).await?;
                slot.vault.rules.now()?;
                let facts = slot.facts().await?;
                // The owner can take the vault back while the facts load.
                slot.vault.rules.now()?;
                // Newer rules can show a folder that these facts must hide.
                let rows = facts.rows(&names, &*facts.rules()?)?;
                drop((guard, busy));
                let last = slot.settings.lock().unwrap().last(&agent);
                let mut reply = json!({ "settings": rows });
                if let Some(last) = last {
                    reply["last_suggestion"] = last;
                }
                put(out, reply)
            }
            (Op::SettingsSuggest { name, changes }, Some(agent)) => {
                check_names(&agent, name.trim())?;
                check_size(&changes).map_err(Error::Bad)?;
                let busy = slot.gate_of_agents.ready(&slot.script).await?;
                slot.vault.rules.now()?;
                let facts = slot.facts().await?;
                // The owner can take the vault back while the facts load.
                slot.vault.rules.now()?;
                let suggested = facts.suggest(&changes)?;
                let name = name.trim().to_string();
                // Without the idle ones, which would undo a later change of the owner.
                let changes = suggested.changes.iter();
                let changes = changes.map(|(path, value)| (path.clone(), json!(value)));
                let changes = changes.collect();
                let id =
                    slot.change_cards(|q| q.push(agent, keyed, name, changes, Instant::now()))?;
                drop((guard, busy));
                put(out, told(id, &suggested))
            }
            (Op::SettingsRead { .. } | Op::SettingsSuggest { .. }, None) => {
                Err(Error::Bad("only an agent asks for this".into()))
            }
            (Op::SettingsCards, None) => put(out, slot.settings.lock().unwrap().cards()),
            (Op::SettingsAnswer { id, outcome }, None) => {
                slot.change_cards(|q| q.answer(id, outcome))?;
                put(out, json!({}))
            }
            (_, Some(_)) => Err(Error::Denied(
                "only the app can answer a suggestion for the settings".into(),
            )),
            (_, None) => Err(Error::Bad("not a request about the settings".into())),
        }
    }
}

impl Slot {
    /// Changes the queue and tells the windows, in the order of the changes.
    fn change_cards<T>(&self, change: impl FnOnce(&mut Queue) -> Result<T>) -> Result<T> {
        let mut queue = self.settings.lock().unwrap();
        let done = change(&mut queue)?;
        let cards = queue.cards().to_vec();
        let _ = self
            .vault
            .collab_events
            .send(Event::SettingsCards { cards });
        Ok(done)
    }

    async fn facts(&self) -> Result<Facts> {
        let loaded = self.gate_of_agents.loaded().await;
        let (root, global) = (self.vault.root.clone(), self.gate_of_agents.global());
        let texts = blocking(move || {
            let vault = read_vault_config(&root);
            let global = global.map_or(Ok(None), |folder| read_global_config(&folder));
            // The reason can have a path or a text of the owner.
            let no_read =
                |_| Error::Conflict("rnote cannot read the settings of this vault".into());
            Ok((vault.map_err(no_read)?, global.map_err(no_read)?))
        });
        let (vault, global) = texts.await?;
        let mut given = ThemeValues::default();
        let mut state = Default::default();
        if let Some((scripts, loaded)) = loaded {
            if loaded.has_theme {
                let theme = loaded
                    .theme
                    .get_or_try_init(|| self.theme(&scripts, loaded.scripts));
                given = theme.await?.clone();
            }
            state = loaded;
        }
        Facts::new(vault, global, state, given)
    }

    /// The theme that the scripts give, each mode from a run in that mode.
    async fn theme(&self, scripts: &Scripts, of: Option<u64>) -> Result<ThemeValues> {
        let mut closed = self.closed.subscribe();
        let runs = async {
            let light = scripts.theme("light", default_palette(false)).await?;
            let dark = scripts.theme("dark", default_palette(true)).await?;
            Ok::<_, rnote_client::script::ExtError>((light, dark))
        };
        let no_run = || Error::Conflict("the theme of this vault did not run; try again".into());
        let (light, dark) = tokio::select! {
            runs = runs => runs.map_err(|_| no_run())?,
            _ = closed.wait_for(|closed| *closed) => return Err(closing()),
        };
        // Newer scripts took their place, and their state is on its way.
        if light.scripts != of || dark.scripts != of {
            return Err(no_run());
        }
        let read = |run: ThemeRun| ThemeValues::read(&run.calls).0;
        Ok(ThemeValues::of_modes(read(light), read(dark)))
    }
}
