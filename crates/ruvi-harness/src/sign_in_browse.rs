//! Has Ruvi open the provider's page for a sign-in that waits.

use ruvi_plugin_sdk::protocol::{
    BrowserOpenParams, BrowserOpenResult, Capability, METHOD_NOT_FOUND, PERMISSION_DENIED, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;

use super::SignInView;
use crate::sign_in_rows::{Browser, Page};

impl SignInView {
    /// Asks Ruvi to open the page of the sign-in that waits.
    pub(super) async fn browse(&self, host: &Host) {
        let address = self.lock().as_ref().and_then(|open| open.address.clone());
        let Some(url) = address else { return };
        self.browser(host, Browser::Asking).await;
        let params = BrowserOpenParams { url };
        let answer = host
            .request::<_, BrowserOpenResult>(methods::BROWSER_OPEN, &params)
            .await;
        let browser = match answer {
            Ok(BrowserOpenResult { opened: true }) => Browser::Opened,
            Ok(BrowserOpenResult { opened: false }) => Browser::Refused,
            Err(err) => {
                let why = match err.code {
                    METHOD_NOT_FOUND => "this Ruvi can't open it, so update Ruvi".to_owned(),
                    PERMISSION_DENIED => format!(
                        "add \"{}\" to allow in [plugin.ruvi-harness]",
                        Capability::OpenLinks.name()
                    ),
                    _ => err.message,
                };
                Browser::Failed(why)
            }
        };
        self.browser(host, browser).await;
    }

    /// Shows how the page got to the browser, while the sign-in still waits.
    async fn browser(&self, host: &Host, now: Browser) {
        self.change(host, |open| {
            if let Page::Waiting(_, browser) | Page::Code(_, browser) = &mut open.page {
                *browser = now;
            }
        })
        .await;
    }
}
