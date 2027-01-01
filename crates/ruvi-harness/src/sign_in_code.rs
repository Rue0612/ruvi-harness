//! The code that the user pastes, for a sign-in whose answer can't come back
//! from the browser (harness ADR `0096`).

use ruvi_plugin_sdk::protocol::{UiFieldSubmitParams, ViewId};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use super::SignInView;
use crate::models_view::ask;
use crate::sign_in_rows::Page;

impl SignInView {
    /// The code in a `ui/field/submit` of this window, for
    /// [`Self::send_code`]. `None` when it isn't its own.
    pub fn field(&self, params: &Value) -> Option<String> {
        let UiFieldSubmitParams {
            view: ViewId(view),
            text,
        } = serde_json::from_value(params.clone()).ok()?;
        let open = self.lock();
        let open = open.as_ref().filter(|o| o.view == view)?;
        matches!(open.page, Page::Code(..)).then_some(text)
    }

    /// Gives the pasted `code` to the sign-in that waits for one.
    pub async fn send_code(&self, host: &Host, code: String) {
        let waits = self.lock().as_ref().and_then(|open| match &open.page {
            Page::Code(at, browser) => Some((*at, browser.clone())),
            _ => None,
        });
        let Some((at, browser)) = waits else { return };
        let Some((socket, agent)) = self.place(at) else {
            return;
        };
        self.change(host, |open| {
            open.page = Page::Checking(at);
            open.problem = None;
        })
        .await;
        let sent = ask(
            &socket,
            "sign_in/code",
            json!({ "agent": agent, "code": code }),
        )
        .await;
        // How the sign-in ends comes from `sign_in/start`. A code that the
        // daemon didn't take leaves it waiting.
        if let Err(problem) = sent {
            self.change(host, |open| {
                if open.page == Page::Checking(at) {
                    open.page = Page::Code(at, browser);
                    open.problem = Some(problem);
                }
            })
            .await;
        }
    }
}
