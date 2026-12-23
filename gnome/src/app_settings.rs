//! The General page of Preferences: settings of the whole app.

use super::Window;
use adw::prelude::*;
use gtk::glib;
use serde_json::json;
use std::rc::Rc;

impl Window {
    /// Filled in as the settings are read.
    pub fn general_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title("General")
            .icon_name("preferences-system-symbolic")
            .build();
        let (w, weak) = (self.clone(), page.downgrade());
        glib::spawn_future_local(async move {
            let wanted = json!({ "keys": ["proxy"] });
            let prefs = match w.core.call("app.prefsGet", wanted).await {
                Ok(prefs) => prefs,
                Err(err) => {
                    // Shown without values, a change would replace unseen ones.
                    w.say_in_front(&format!("Couldn't read the settings: {err}"));
                    return;
                }
            };
            let Some(page) = weak.upgrade() else { return };
            page.add(&w.app_proxy_group(&prefs["prefs"]["proxy"]));
        });
        page
    }
}
