//! Keeps the screen on, through D-Bus.

use std::time::Duration;
use tracing::{debug, info, warn};
use zbus::{Proxy, block_on};

/// The screensaver service of the desktop. Failures are never important.
pub struct ScreenSaver {
    proxy: Option<Proxy<'static>>,
    /// What identifies our request, while there is one.
    cookie: Option<u32>,
}

impl ScreenSaver {
    pub fn new() -> Self {
        // Some desktops have their own name for the same interface.
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let owner = if desktop.contains("XFCE") {
            "xfce"
        } else if desktop.contains("MATE") {
            "mate"
        } else {
            "freedesktop"
        };
        let name = format!("org.{owner}.ScreenSaver");
        let path = format!("/org/{owner}/ScreenSaver");
        let proxy = block_on(async {
            let connection = zbus::connection::Builder::session()
                .method_timeout(Duration::from_secs(2))
                .build()
                .await?;
            Proxy::new_owned(connection, name.clone(), path, name).await
        });
        if let Err(error) = &proxy {
            warn!("the screensaver cannot be stopped: {error}");
        }
        Self {
            proxy: proxy.ok(),
            cookie: None,
        }
    }

    pub fn inhibit(&mut self, yes: bool) {
        let Some(proxy) = &self.proxy else {
            return;
        };
        if yes == self.cookie.is_some() {
            return;
        }
        if let Some(cookie) = self.cookie.take() {
            let result: zbus::Result<()> = block_on(proxy.call("UnInhibit", &(cookie)));
            debug!("the screensaver works again: {result:?}");
            return;
        }
        let reason = ("UxPlay", "receiving video");
        match block_on(proxy.call("Inhibit", &reason)) {
            Ok(cookie) => self.cookie = Some(cookie),
            Err(error) => {
                info!("there is no screensaver to stop: {error}");
                self.proxy = None;
            }
        }
    }
}
