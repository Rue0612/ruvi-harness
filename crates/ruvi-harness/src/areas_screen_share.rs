//! The team of two projects on the screen of the teams (harness decision
//! `0153`). Everything here only changes the draft, which counts after the
//! user's yes like any other change.

use ruvi_plugin_sdk::protocol::Level;
use ruvi_plugin_sdk::tokio::host::Host;

use super::{AreasScreen, name_of};
use crate::areas_cards::Picking;
use crate::areas_draft::Draft;
use crate::areas_share::{Asks, CHOOSE, Choice, Offer, name_in};
use crate::areas_state::Source;
use crate::plugin::show;
use crate::singleton_float::{self, lock};

/// Told when there is no project to choose.
const NONE_OPEN: &str = "open the other project in a Ruvi of its own first";

impl AreasScreen {
    /// Opens the screen and asks what to do with `offer`.
    pub async fn share(&self, host: &Host, source: Source, offer: Offer) {
        self.open(host, source, false).await;
        let _turn = self.turn.lock().await;
        let asks = self.with(|state| {
            state.picking = None;
            let asks = Asks::share(&offer, &state.draft.teams);
            state.flow.map(|_| asks)
        });
        if let Some(asks) = asks.flatten() {
            self.ask(host, asks).await;
        }
    }

    /// Asks which project `team` works with.
    pub(super) async fn ask_which(&self, host: &Host, team: u64) {
        let asks = self.with(|state| {
            let others = state.source.other_projects();
            let team = state.draft.team(team)?;
            Some(Asks::which(team, &state.source.project(), &others))
        });
        match asks.flatten() {
            Some(Some(asks)) => self.ask(host, asks).await,
            Some(None) => show(host, true, Level::Info, NONE_OPEN.to_owned()).await,
            None => {}
        }
    }

    async fn ask(&self, host: &Host, asks: Asks) {
        if let Some((view, cols)) = singleton_float::show(&self.asks, host, asks).await {
            singleton_float::lay_out(&self.asks, host, view, cols);
        }
    }

    /// Does what the user chose on `line` of the window that asks.
    pub(super) async fn chosen(&self, host: &Host, action: &str, line: usize) {
        let choice = {
            let asks = lock(&self.asks);
            asks.as_ref().and_then(|asks| asks.choice(line)).cloned()
        };
        let does = |choice: &Choice| action == CHOOSE && *choice != Choice::Text;
        let Some(choice) = choice.filter(does) else {
            return;
        };
        self.close_asks(host).await;
        match choice {
            Choice::Text | Choice::NotNow => {}
            Choice::With(team, with) => {
                let shared = |draft: &mut Draft| {
                    let name = name_of(draft, team);
                    let note = with.as_ref().map_or_else(
                        || format!("{name} works only here"),
                        |with| format!("{name} works with {}", name_in(&with.project)),
                    );
                    draft.share(team, with);
                    (None, note)
                };
                self.change(host, shared).await;
            }
            Choice::New(Offer { with, .. }, team) => {
                let created = |draft: &mut Draft| {
                    let note = format!("new team {team}, with {}", name_in(&with.project));
                    (Some(draft.create_shared(&team, with)), note)
                };
                self.change(host, created).await;
            }
            Choice::Pick(offer) => self.pick(host, Picking::Share(offer)).await,
        }
    }

    pub(super) async fn close_asks(&self, host: &Host) {
        let asks = lock(&self.asks).take();
        if let Some(asks) = asks {
            singleton_float::close(host, singleton_float::FloatState::view_id(&asks)).await;
        }
    }
}
