//! The themes that agents suggest for this vault, until the owner answers.

use std::time::Instant;

use rnote_client::proto::{SettingsOutcome, SettingsSuggestion};

use super::*;
use crate::sidebar;

/// How long the notes show no theme of an agent after a Discard.
const QUIET_FOR: Duration = Duration::from_secs(600);

#[derive(Debug, Default)]
pub(super) struct Offers {
    /// In the order in which the agents came.
    list: Vec<SettingsSuggestion>,
    /// Goes up with each change of the list.
    rev: u64,
    /// Live events so far: a reply that one overtook is read again.
    events: u64,
    /// Until when the notes show nothing of an agent. See `quiet_key`.
    quiet: HashMap<Option<String>, Instant>,
}

/// `None` stands for all agents without a key, as one can come back with another name.
fn quiet_key(offer: &SettingsSuggestion) -> Option<String> {
    offer.keyed.then(|| offer.agent.clone())
}

/// What a card says first. `keyed` is false for an agent that did not prove its name.
pub(crate) fn offer_title(offer: &SettingsSuggestion) -> String {
    let agent = sidebar::agent_name(&offer.agent);
    let key = if offer.keyed { "" } else { " (no key)" };
    format!(
        "{agent}{key} suggests \"{}\"",
        sidebar::plain(&offer.name).trim()
    )
}

impl Vault {
    pub fn offers(&self) -> &[SettingsSuggestion] {
        &self.offers.list
    }

    pub fn offers_rev(&self) -> u64 {
        self.offers.rev
    }

    /// The oldest one that the notes show.
    pub fn offer_over_notes(&self, now: Instant) -> Option<&SettingsSuggestion> {
        let Offers { list, quiet, .. } = &self.offers;
        list.iter().find(|offer| {
            quiet
                .get(&quiet_key(offer))
                .is_none_or(|until| now >= *until)
        })
    }

    /// Tells the engine what became of `offer`, unless it is not the one that waits any more.
    pub fn answer_offer(
        &mut self,
        offer: &SettingsSuggestion,
        outcome: SettingsOutcome,
        cx: &mut Context<Self>,
    ) {
        if outcome == SettingsOutcome::Discarded {
            let until = cx.background_executor().now() + QUIET_FOR;
            self.offers.quiet.insert(quiet_key(offer), until);
            cx.notify();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(QUIET_FOR).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
        let Some(at) = self.offers.list.iter().position(|o| o == offer) else {
            return;
        };
        self.offers.list.remove(at);
        self.offers.rev += 1;
        cx.notify();
        let call = self.call::<serde::de::IgnoredAny>(Op::SettingsAnswer {
            id: offer.id,
            outcome,
        });
        cx.spawn(async move |this, cx| {
            let Err(e) = call.await else { return };
            // Another window answered first, or the engine started again.
            if e.kind == Some(ErrorKind::NotFound) {
                return;
            }
            this.update(cx, |v, cx| {
                v.fail(format!("Cannot answer the suggested theme: {e}"), cx);
                v.load_offers(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn offers_came(&mut self, list: Vec<SettingsSuggestion>, cx: &mut Context<Self>) {
        self.offers.events += 1;
        self.set_offers(list, cx);
    }

    fn set_offers(&mut self, list: Vec<SettingsSuggestion>, cx: &mut Context<Self>) {
        if self.offers.list != list {
            self.offers.list = list;
            self.offers.rev += 1;
            cx.notify();
        }
    }

    pub(super) fn load_offers(&mut self, cx: &mut Context<Self>) {
        if self.name.is_none() {
            return;
        }
        let seen = self.offers.events;
        let list = self.call::<Vec<SettingsSuggestion>>(Op::SettingsCards);
        cx.spawn(async move |this, cx| {
            let Ok(list) = list.await else { return };
            this.update(cx, |v, cx| match v.offers.events == seen {
                true => v.set_offers(list, cx),
                false => v.load_offers(cx),
            })
            .ok();
        })
        .detach();
    }
}
