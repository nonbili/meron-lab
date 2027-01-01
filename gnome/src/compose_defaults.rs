//! The From, Reply-To, Cc and Bcc an account's mail starts with, as in Meron
//! (`account.setComposeDefaults`): adding them to a message, taking them back
//! out of one that moves to another account, and setting them.

use super::chips::{incomplete, joined, opened};
use super::compose::{Draft, bare_address, split_addresses};
use super::i18n::t;
use super::settings::SettingsDialog;
use super::{Window, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// What an account's messages start with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Defaults {
    pub reply_to: String,
    pub cc: String,
    pub bcc: String,
}

/// What a message got from its account's defaults, as opposed to what it was
/// opened with or the user typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Added {
    /// None once the Reply-To is the user's own choice, a cleared one
    /// included.
    reply_to: Option<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
}

/// `list` with `entries` after its own, before one still being typed.
fn with_entries(list: &str, entries: &[String]) -> String {
    if entries.is_empty() {
        return list.to_string();
    }
    let (mut own, typed) = opened(list);
    own.extend_from_slice(entries);
    joined(&own, &typed)
}

fn without_entries(list: &str, entries: &[String]) -> String {
    let gone: Vec<String> = entries.iter().map(|entry| bare_address(entry)).collect();
    let (own, typed) = opened(list);
    let kept: Vec<String> = own
        .iter()
        .filter(|entry| !gone.contains(&bare_address(entry)))
        .cloned()
        .collect();
    if kept.len() == own.len() {
        list.to_string()
    } else {
        joined(&kept, &typed)
    }
}

/// The address new mail from `account` goes out from: the alias set for it,
/// while it is still one. Empty for the account's own.
pub fn default_from(account: &Value) -> String {
    let from = str_of(&account["compose_defaults"], "from");
    account["aliases"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|alias| str_of(alias, "email"))
        .find(|alias| !from.is_empty() && alias.eq_ignore_ascii_case(&from))
        .filter(|alias| !alias.eq_ignore_ascii_case(&str_of(account, "email")))
        .unwrap_or_default()
}

impl Defaults {
    pub fn of(account: &Value) -> Defaults {
        let set = &account["compose_defaults"];
        Defaults {
            reply_to: str_of(set, "reply_to"),
            cc: str_of(set, "cc"),
            bcc: str_of(set, "bcc"),
        }
    }

    /// Add them to `draft`: nobody it already goes to is added again, and a
    /// Reply-To of its own is kept.
    pub fn add_to(&self, draft: &mut Draft) -> Added {
        let mut reached: Vec<String> = [&draft.to, &draft.cc, &draft.bcc]
            .iter()
            .flat_map(|list| split_addresses(list))
            .map(|entry| bare_address(&entry))
            .collect();
        let mut missing = |list: &str| -> Vec<String> {
            let mut missing = Vec::new();
            for entry in split_addresses(list) {
                let address = bare_address(&entry);
                if !reached.contains(&address) {
                    reached.push(address);
                    missing.push(entry);
                }
            }
            missing
        };
        let added = Added {
            reply_to: draft
                .reply_to
                .trim()
                .is_empty()
                .then(|| self.reply_to.clone()),
            cc: missing(&self.cc),
            bcc: missing(&self.bcc),
        };
        draft.cc = with_entries(&draft.cc, &added.cc);
        draft.bcc = with_entries(&draft.bcc, &added.bcc);
        if let Some(reply_to) = &added.reply_to {
            draft.reply_to.clone_from(reply_to);
        }
        added
    }
}

impl Added {
    /// Whether `reply_to` is still the one the defaults gave.
    fn gave_reply_to(&self, reply_to: &str) -> bool {
        // The field may have tidied its separators.
        let written = |list: &str| {
            let (entries, typed) = opened(list);
            joined(&entries, &typed)
        };
        self.reply_to
            .as_ref()
            .is_some_and(|added| written(added) == written(reply_to))
    }

    /// Whether `draft` goes to nobody, and answers go nowhere, but where the
    /// defaults say.
    pub fn is_all_of(&self, draft: &Draft) -> bool {
        draft.to.trim().is_empty()
            && without_entries(&draft.cc, &self.cc).trim().is_empty()
            && without_entries(&draft.bcc, &self.bcc).trim().is_empty()
            && (draft.reply_to.trim().is_empty() || self.gave_reply_to(&draft.reply_to))
    }

    /// The message moves to another account: what it got from the old one is
    /// traded for what the `next` has. What the user typed stays, a Reply-To
    /// they changed or cleared included.
    pub fn trade(&mut self, next: &Defaults, draft: &mut Draft) {
        draft.cc = without_entries(&draft.cc, &self.cc);
        draft.bcc = without_entries(&draft.bcc, &self.bcc);
        let own =
            (!self.gave_reply_to(&draft.reply_to)).then(|| std::mem::take(&mut draft.reply_to));
        if own.is_none() {
            draft.reply_to.clear();
        }
        *self = next.add_to(draft);
        if let Some(own) = own {
            draft.reply_to = own;
            self.reply_to = None;
        }
    }
}

/// The whole addresses in `text`: one still being typed, or that is no
/// address, isn't saved.
fn finished(text: &str) -> String {
    let whole: Vec<String> = split_addresses(text)
        .into_iter()
        .filter(|entry| incomplete(&[entry]).is_empty())
        .collect();
    whole.join(", ")
}

/// The account's `compose_defaults` with `edits` made to them, as the core
/// takes them: all at once.
fn edited(account: &Value, edits: &[(&'static str, String)]) -> Value {
    let set = &account["compose_defaults"];
    let mut params = json!({ "id": str_of(account, "id") });
    for key in ["from", "reply_to", "cc", "bcc"] {
        params[key] = json!(str_of(set, key));
    }
    for (key, value) in edits {
        params[*key] = json!(value);
    }
    params
}

/// One of the lists of addresses set.
struct Field {
    key: &'static str,
    row: adw::EntryRow,
    /// Typed in since it was last saved.
    typed: Cell<bool>,
}

/// The rows an account's defaults are set in.
struct Rows {
    w: Weak<Window>,
    id: String,
    from: adw::ComboRow,
    /// The addresses to choose from, empty for the account's own.
    addresses: RefCell<Vec<String>>,
    fields: Vec<Field>,
    /// Set while the rows are filled in, which is no edit.
    filling: Cell<bool>,
    /// What is yet to be saved, in order: each save takes all there is.
    edits: RefCell<Vec<(&'static str, String)>>,
    saving: Cell<bool>,
}

impl Rows {
    /// Show what the account has, but in a field being typed in, or with
    /// something unfinished in it.
    fn fill(&self) {
        // What is on its way to the core is shown already.
        if self.saving.get() {
            return;
        }
        let Some(account) = self.w.upgrade().and_then(|w| w.account(&self.id)) else {
            return;
        };
        self.filling.set(true);
        let own = str_of(&account, "email");
        let mut addresses = vec![String::new()];
        for alias in account["aliases"].as_array().into_iter().flatten() {
            let email = str_of(alias, "email");
            let known = |known: &String| known.eq_ignore_ascii_case(&email);
            if !email.trim().is_empty()
                && !email.eq_ignore_ascii_case(&own)
                && !addresses.iter().any(known)
            {
                addresses.push(email);
            }
        }
        if *self.addresses.borrow() != addresses {
            let names: Vec<&str> = std::iter::once(own.as_str())
                .chain(addresses[1..].iter().map(String::as_str))
                .collect();
            self.from.set_model(Some(&gtk::StringList::new(&names)));
            self.from.set_visible(addresses.len() > 1);
            self.addresses.replace(addresses);
        }
        let from = default_from(&account);
        let at = self.addresses.borrow().iter().position(|one| *one == from);
        self.from.set_selected(at.unwrap_or(0) as u32);
        for field in &self.fields {
            let set = str_of(&account["compose_defaults"], field.key);
            let text = field.row.text();
            if !field.typed.get() && incomplete(&[&text]).is_empty() && text != set {
                field.row.set_text(&set);
            }
        }
        self.filling.set(false);
    }

    /// Save what was typed. Never while it is: `ada@example.co` is a whole
    /// address on the way to `ada@example.com`.
    fn save_typed(self: &Rc<Self>) {
        for field in &self.fields {
            if field.typed.replace(false) {
                let text = field.row.text();
                let wrong = !incomplete(&[&text]).is_empty();
                if wrong {
                    field.row.add_css_class("error");
                }
                let title = wrong.then(|| t("composer.invalidRecipient.title"));
                field.row.set_tooltip_text(title);
                self.edits.borrow_mut().push((field.key, finished(&text)));
            }
        }
        self.save();
    }

    /// One save at a time, each of what the account has by then, so that none
    /// undoes another's.
    fn save(self: &Rc<Self>) {
        if self.edits.borrow().is_empty() || self.saving.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            loop {
                let edits = this.edits.take();
                let Some(w) = this.w.upgrade().filter(|_| !edits.is_empty()) else {
                    break;
                };
                let Some(account) = w.account(&this.id) else {
                    break;
                };
                let params = edited(&account, &edits);
                if params != edited(&account, &[]) {
                    w.set_account("account.setComposeDefaults", params).await;
                }
            }
            this.saving.set(false);
            // As the account has it from here on, a failed save included.
            this.fill();
        });
    }
}

impl Window {
    /// The addresses the account's mail starts with, and what fills them in
    /// again as the account changes.
    pub fn compose_defaults_group(
        self: &Rc<Self>,
        dialog: &SettingsDialog,
        id: &str,
    ) -> (adw::PreferencesGroup, impl Fn() + 'static) {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.account.composeDefaults"))
            .build();
        let from = adw::ComboRow::builder()
            .title(t("composer.fields.from"))
            .subtitle(t("settings.account.defaultFromHint"))
            .visible(false)
            .build();
        group.add(&from);
        let copies = t("settings.account.defaultCopiesHint");
        let fields = [
            (
                "reply_to",
                t("chat.replyTo"),
                t("settings.account.defaultReplyToHint"),
            ),
            ("cc", t("composer.fields.cc"), copies),
            ("bcc", t("composer.fields.bcc"), copies),
        ]
        .map(|(key, title, hint)| {
            let row = adw::EntryRow::builder().title(title).build();
            // An entry row has no subtitle.
            let about = gtk::Image::builder()
                .icon_name("dialog-information-symbolic")
                .tooltip_text(hint)
                .css_classes(["dim-label"])
                .build();
            row.add_suffix(&about);
            row.upcast_ref::<gtk::Widget>()
                .update_property(&[gtk::accessible::Property::Description(hint)]);
            group.add(&row);
            Field {
                key,
                row,
                typed: Cell::new(false),
            }
        });
        let rows = Rc::new(Rows {
            w: Rc::downgrade(self),
            id: id.to_string(),
            from,
            addresses: RefCell::default(),
            fields: Vec::from(fields),
            filling: Cell::new(false),
            edits: RefCell::default(),
            saving: Cell::new(false),
        });
        rows.fill();
        let weak = Rc::downgrade(&rows);
        rows.from.connect_selected_notify(move |from| {
            let Some(rows) = weak.upgrade().filter(|rows| !rows.filling.get()) else {
                return;
            };
            let chosen = rows
                .addresses
                .borrow()
                .get(from.selected() as usize)
                .cloned();
            if let Some(chosen) = chosen {
                rows.edits.borrow_mut().push(("from", chosen));
                rows.save();
            }
        });
        for (at, field) in rows.fields.iter().enumerate() {
            let account = id.to_string();
            self.suggest_recipients(&field.row, move || account.clone(), None);
            let weak = Rc::downgrade(&rows);
            field.row.connect_changed(move |row| {
                if let Some(rows) = weak.upgrade().filter(|rows| !rows.filling.get()) {
                    rows.fields[at].typed.set(true);
                    row.remove_css_class("error");
                }
            });
            let save = {
                let weak = Rc::downgrade(&rows);
                move || {
                    if let Some(rows) = weak.upgrade() {
                        rows.save_typed();
                    }
                }
            };
            let on_enter = save.clone();
            field.row.connect_entry_activated(move |_| on_enter());
            let leave = gtk::EventControllerFocus::new();
            leave.connect_leave(move |_| save());
            field.row.add_controller(leave);
        }
        let weak = Rc::downgrade(&rows);
        // Kept until then. Closed with the keyboard, a field isn't left first.
        dialog.on_page_leave(move || rows.save_typed());
        (group, move || {
            if let Some(rows) = weak.upgrade() {
                rows.fill();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORDS: &str = "Records <records@example.com>";

    fn work() -> Defaults {
        Defaults {
            reply_to: "team@example.com".into(),
            cc: format!("{RECORDS}, them@example.com"),
            bcc: "archive@example.com".into(),
        }
    }

    fn home() -> Defaults {
        Defaults {
            cc: "family@example.com".into(),
            ..Defaults::default()
        }
    }

    fn lists(draft: &Draft) -> [&str; 3] {
        [&draft.reply_to, &draft.cc, &draft.bcc]
    }

    #[test]
    fn a_new_message_starts_with_them_and_is_still_unwritten() {
        let mut draft = Draft::default();
        let added = work().add_to(&mut draft);
        assert_eq!(
            lists(&draft),
            [
                "team@example.com",
                "Records <records@example.com>, them@example.com",
                "archive@example.com"
            ]
        );
        assert!(added.is_all_of(&draft));
        let more = Draft {
            bcc: format!("{}, ada@example.com", draft.bcc),
            ..draft.clone()
        };
        assert!(!added.is_all_of(&more));
        // Only its separators tidied, a Reply-To is still the defaults'.
        draft.reply_to = "team@example.com, ".into();
        assert!(added.is_all_of(&draft));
        draft.reply_to = "mine@example.com".into();
        assert!(!added.is_all_of(&draft));
    }

    #[test]
    fn an_account_without_any_leaves_a_message_as_it_was() {
        let mut draft = Draft {
            cc: "ada@example.com".into(),
            ..Draft::default()
        };
        let before = draft.clone();
        let added = Defaults::of(&json!({ "compose_defaults": null })).add_to(&mut draft);
        assert_eq!(draft, before);
        assert!(!added.is_all_of(&draft));
    }

    #[test]
    fn nobody_it_goes_to_already_is_added() {
        let mut draft = Draft::to("Them <THEM@example.com>");
        work().add_to(&mut draft);
        assert_eq!(draft.cc, RECORDS);
        // Nor anyone twice, whatever their case.
        let both = Defaults {
            cc: "ADA@example.com".into(),
            bcc: "ada@example.com, bo@example.com".into(),
            ..Defaults::default()
        };
        let mut draft = Draft::default();
        both.add_to(&mut draft);
        assert_eq!(lists(&draft), ["", "ADA@example.com", "bo@example.com"]);
    }

    #[test]
    fn a_reply_to_of_its_own_stays() {
        let mut draft = Draft {
            reply_to: "mine@example.com".into(),
            ..Draft::default()
        };
        work().add_to(&mut draft);
        assert_eq!(draft.reply_to, "mine@example.com");
    }

    #[test]
    fn they_are_traded_for_those_of_another_account() {
        let mut draft = Draft {
            cc: "ada@example.com".into(),
            ..Draft::default()
        };
        let mut added = work().add_to(&mut draft);
        added.trade(&home(), &mut draft);
        assert_eq!(
            lists(&draft),
            ["", "ada@example.com, family@example.com", ""]
        );
        added.trade(&Defaults::default(), &mut draft);
        assert_eq!(lists(&draft), ["", "ada@example.com", ""]);
        // One half typed stays the one being typed.
        draft.cc = "ada@example.com, bo".into();
        added.trade(&home(), &mut draft);
        assert_eq!(draft.cc, "ada@example.com, family@example.com, bo");
        added.trade(&Defaults::default(), &mut draft);
        assert_eq!(draft.cc, "ada@example.com, bo");
    }

    #[test]
    fn a_reply_to_changed_or_cleared_survives_the_trade() {
        let house = Defaults {
            reply_to: "house@example.com".into(),
            ..Defaults::default()
        };
        for own in ["", "mine@example.com"] {
            let mut draft = Draft::default();
            let mut added = work().add_to(&mut draft);
            draft.reply_to = own.into();
            added.trade(&house, &mut draft);
            assert_eq!(draft.reply_to, own);
            added.trade(&work(), &mut draft);
            assert_eq!(draft.reply_to, own);
        }
        let mut draft = Draft::default();
        let mut added = work().add_to(&mut draft);
        added.trade(&house, &mut draft);
        assert_eq!(draft.reply_to, "house@example.com");
    }

    #[test]
    fn new_mail_goes_out_from_the_alias_set_while_it_is_one() {
        let account = |from: &str| {
            json!({
                "email": "ann@a.test",
                "aliases": [{ "email": "Sales@a.test" }],
                "compose_defaults": { "from": from },
            })
        };
        assert_eq!(default_from(&account("sales@a.test")), "Sales@a.test");
        for from in ["", "ann@a.test", "gone@a.test"] {
            assert_eq!(default_from(&account(from)), "");
        }
        assert_eq!(default_from(&json!({ "email": "ann@a.test" })), "");
    }

    #[test]
    fn only_whole_addresses_are_saved() {
        assert_eq!(
            finished("Ada <ada@example.com>, bo, cy@example.com"),
            "Ada <ada@example.com>, cy@example.com"
        );
        assert_eq!(finished("ada"), "");
    }

    #[test]
    fn an_edit_leaves_the_other_fields_alone() {
        let account = json!({
            "id": "a",
            "compose_defaults": { "from": "s@a.test", "reply_to": "r@a.test", "cc": "c@a.test", "bcc": "" },
        });
        assert_eq!(
            edited(&account, &[("cc", String::new())]),
            json!({ "id": "a", "from": "s@a.test", "reply_to": "r@a.test", "cc": "", "bcc": "" })
        );
        assert_eq!(
            edited(&json!({ "id": "b" }), &[("bcc", "x@a.test".into())]),
            json!({ "id": "b", "from": "", "reply_to": "", "cc": "", "bcc": "x@a.test" })
        );
    }
}
