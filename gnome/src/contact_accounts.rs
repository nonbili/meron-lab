//! The Contacts page of Preferences: the address book on this computer, in
//! and out of files, and the accounts whose address books sync, on a CardDAV
//! server or with Google, as in Meron.

use super::dav::CONTACTS;
use super::{Window, ask, pictures, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

type Adding = Box<dyn Fn(&Rc<Window>, Rc<dyn Fn()>)>;
type OnAccount = Box<dyn Fn(Rc<Page>, Rc<Window>)>;

struct Page {
    w: Weak<Window>,
    page: glib::WeakRef<adw::PreferencesPage>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
}

impl Window {
    pub fn contacts_page(self: &Rc<Self>, dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title("Contacts")
            .name("contacts")
            .icon_name("avatar-default-symbolic")
            .build();
        let this = Rc::new(Page {
            w: Rc::downgrade(self),
            page: page.downgrade(),
            groups: RefCell::default(),
        });
        this.load();
        let weak = Rc::downgrade(&this);
        self.contact_accounts_changed.replace(Some(Rc::new(move || {
            if let Some(this) = weak.upgrade() {
                this.load();
            }
        })));
        let (kept, w) = (RefCell::new(Some(this)), Rc::downgrade(self));
        dialog.connect_closed(move |_| {
            kept.take();
            if let Some(w) = w.upgrade() {
                w.contact_accounts_changed.take();
            }
        });
        page
    }
}

impl Page {
    fn load(self: &Rc<Self>) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            let accounts = match w.core.call("carddav.accounts", json!({})).await {
                Ok(answer) => answer["accounts"].as_array().cloned().unwrap_or_default(),
                Err(err) => {
                    w.say_in_front(&format!("Couldn't read the address books: {err}"));
                    return;
                }
            };
            let Some(page) = this.page.upgrade() else {
                return;
            };
            for group in this.groups.take() {
                page.remove(&group);
            }
            let (local, synced): (Vec<&Value>, Vec<&Value>) = accounts
                .iter()
                .partition(|account| account["local"] == true);
            let mut groups = vec![this.local(&w, local.first().copied())];
            if w.core.offers("carddav.add") {
                groups.push(this.accounts(&w, &synced));
            }
            for group in &groups {
                page.add(group);
            }
            this.groups.replace(groups);
        });
    }

    fn reload(self: &Rc<Self>) -> Rc<dyn Fn()> {
        let this = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(this) = this.upgrade() {
                this.load();
                if let Some(w) = this.w.upgrade() {
                    w.contacts_changed();
                }
            }
        })
    }

    fn local(self: &Rc<Self>, w: &Rc<Window>, account: Option<&Value>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let pictures = adw::SwitchRow::builder()
            .title("Show Senders' Pictures")
            .subtitle(
                "Sends a hash of each sender's address to Gravatar and, failing that, their \
                 domain to DuckDuckGo",
            )
            .active(w.show_pictures())
            .build();
        let weak = Rc::downgrade(w);
        pictures.connect_active_notify(move |row| {
            let (w, on) = (weak.upgrade(), row.is_active());
            glib::spawn_future_local(async move {
                if let Some(w) = w
                    && w.set_pref(pictures::PREF, json!(on)).await
                {
                    w.set_show_pictures(on);
                }
            });
        });
        group.add(&pictures);
        if !w.core.offers("carddav.contacts") {
            return group;
        }
        let count = account
            .and_then(|account| account["books"][0]["count"].as_u64())
            .unwrap_or(0);
        let row = adw::ActionRow::builder()
            .title("Local Address Book")
            .subtitle(match count {
                1 => "1 contact, kept on this computer".to_string(),
                many => format!("{many} contacts, kept on this computer"),
            })
            .build();
        for (icon, tooltip, run) in [
            (
                "document-open-symbolic",
                "Import Contacts…",
                Window::import_contacts as fn(&Rc<Window>),
            ),
            (
                "document-save-symbolic",
                "Export Contacts…",
                Window::export_contacts,
            ),
        ] {
            let button = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let w = Rc::downgrade(w);
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    run(&w);
                }
            });
            row.add_suffix(&button);
        }
        group.add(&row);
        group
    }

    fn accounts(self: &Rc<Self>, w: &Rc<Window>, accounts: &[&Value]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Accounts")
            .description(
                "Sync contacts from a CardDAV server or Google. Changes to them are saved to the \
                 server.",
            )
            .build();
        for account in accounts {
            group.add(&self.account(account));
        }
        let button = |title: &str, icon: &str, run: Adding| {
            let row = adw::ButtonRow::builder().title(title).build();
            if !icon.is_empty() {
                row.set_start_icon_name(Some(icon));
            }
            let (w, then) = (Rc::downgrade(w), self.reload());
            row.connect_activated(move |_| {
                if let Some(w) = w.upgrade() {
                    run(&w, then.clone());
                }
            });
            group.add(&row);
        };
        button(
            "Add Account…",
            "list-add-symbolic",
            Box::new(|w, then| w.add_dav(&CONTACTS, then)),
        );
        button(
            "Sign In with Google…",
            "",
            Box::new(|w, then| w.add_google(&CONTACTS, None, then)),
        );
        group
    }

    fn account(self: &Rc<Self>, account: &Value) -> adw::ExpanderRow {
        let (id, email) = (str_of(account, "id"), str_of(account, "username"));
        let google = account["google"] == true;
        let row = adw::ExpanderRow::builder()
            .title(&email)
            .subtitle(if google {
                "Google".to_string()
            } else {
                str_of(account, "server")
            })
            .use_markup(false)
            .build();
        let books = account["books"].as_array().cloned().unwrap_or_default();
        for book in &books {
            let switch = adw::SwitchRow::builder()
                .title(str_of(book, "name"))
                .use_markup(false)
                .active(book["enabled"] == true)
                .build();
            match book["skipped"].as_i64().unwrap_or(0) {
                0 => {}
                1 => switch.set_subtitle("1 unreadable contact skipped"),
                many => switch.set_subtitle(&format!("{many} unreadable contacts skipped")),
            }
            let (this, book_id, account_id) = (Rc::downgrade(self), book["id"].clone(), id.clone());
            switch.connect_active_notify(move |switch| {
                let Some(this) = this.upgrade() else { return };
                let on = switch.is_active();
                let params = json!({ "book_id": book_id, "enabled": on });
                let account_id = account_id.clone();
                glib::spawn_future_local(async move {
                    let Some(w) = this.w.upgrade() else { return };
                    if w.change_dav("carddav.setBookEnabled", params).await && on {
                        // Switched on, it is read for the first time.
                        this.sync(&w, &account_id).await;
                    }
                    this.reload()();
                });
            });
            row.add_row(&switch);
        }
        if books.is_empty() {
            row.add_row(
                &adw::ActionRow::builder()
                    .title("No address books on this account")
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        let button = |title: &str, run: OnAccount| {
            let button = adw::ButtonRow::builder().title(title).build();
            let this = Rc::downgrade(self);
            button.connect_activated(move |_| {
                if let Some(this) = this.upgrade()
                    && let Some(w) = this.w.upgrade()
                {
                    run(this, w);
                }
            });
            button
        };
        let account_id = id.clone();
        row.add_row(&button(
            "Sync Now",
            Box::new(move |this, w| {
                let id = account_id.clone();
                glib::spawn_future_local(async move {
                    if this.sync(&w, &id).await {
                        w.say_in_front("Contacts synced");
                    }
                    this.reload()();
                });
            }),
        ));
        if google {
            let known = (id.clone(), email.clone());
            row.add_row(&button(
                "Sign In Again…",
                Box::new(move |this, w| {
                    w.add_google(&CONTACTS, Some(known.clone()), this.reload());
                }),
            ));
        }
        let remove = button(
            "Remove Account…",
            Box::new(move |this, w| {
                let (id, email) = (id.clone(), email.clone());
                glib::spawn_future_local(async move {
                    let sure = ask::confirm(
                        &w.front(),
                        &format!("Remove the Contacts of {email}?"),
                        "They are removed from this computer but stay on the server.",
                        "_Remove",
                        true,
                    )
                    .await;
                    if sure {
                        w.change_dav("carddav.remove", json!({ "account_id": id }))
                            .await;
                        this.reload()();
                    }
                });
            }),
        );
        remove.add_css_class("destructive-action");
        row.add_row(&remove);
        row
    }

    async fn sync(&self, w: &Rc<Window>, id: &str) -> bool {
        w.change_dav("carddav.sync", json!({ "account_id": id }))
            .await
    }
}
