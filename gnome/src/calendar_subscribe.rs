//! Subscribing to a calendar published at an address, an iCalendar (.ics) or
//! webcal one: read-only, and without a login, as in Meron.

use super::i18n::{because, fill_in, t};
use super::{Window, feeds, str_of};
use adw::prelude::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

/// The accounts in an answer, by id.
fn ids(answer: &Value) -> Vec<String> {
    let accounts = answer["accounts"].as_array().into_iter().flatten();
    accounts.map(|account| str_of(account, "id")).collect()
}

impl Window {
    /// Ask for a calendar's address and subscribe to it. It is read before it
    /// is kept, so that a wrong one is said in the form.
    pub fn subscribe_calendar(self: &Rc<Self>, then: Rc<dyn Fn()>) {
        let address = adw::EntryRow::builder()
            .title(t("settings.calendars.subscribeUrl"))
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let name = adw::EntryRow::builder()
            .title(t("settings.calendars.accountNameOptional"))
            .build();
        let group = adw::PreferencesGroup::builder()
            .description(t("settings.calendars.subscribeHint"))
            .build();
        group.add(&address);
        group.add(&name);
        let (w, first) = (self.clone(), address.clone());
        // Backed out of while the address was still being read.
        let gone = Rc::new(Cell::new(false));
        let closed = gone.clone();
        let (dialog, _) = feeds::form(
            t("settings.calendars.subscribe"),
            t("settings.calendars.subscribeAction"),
            &[&group],
            move || {
                let url = address.text().trim().to_string();
                let params = json!({ "url": url, "name": name.text().trim() });
                let (w, then, gone) = (w.clone(), then.clone(), gone.clone());
                async move {
                    if url.is_empty() {
                        return Err(fill_in("settings.calendars.subscribeUrl"));
                    }
                    let before = w.core.call("caldav.accounts", json!({})).await?;
                    let added = w.core.call("caldav.subscribe", params).await;
                    let added = added
                        .map_err(|err| because(t("settings.calendars.subscribeFailed"), &err))?;
                    let id = str_of(&added, "account_id");
                    if gone.get() && !ids(&before).contains(&id) {
                        w.change_dav("caldav.remove", json!({ "account_id": id }))
                            .await;
                    }
                    then();
                    Ok(())
                }
            },
        );
        dialog.connect_closed(move |_| closed.set(true));
        dialog.present(Some(&self.front()));
        first.grab_focus();
    }
}
