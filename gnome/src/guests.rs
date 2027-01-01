//! Who an event invites, needed or optional, and who will mail them: the
//! calendar's server, or a mail account here, as in Meron. The core sends the
//! invitations as the event is saved, tells guests of changes that they would
//! see and of its being off, and records what they answer.

use super::chips::{Chips, Fields};
use super::compose::{address_as_written, address_name, bare_address, sendable, split_addresses};
use super::i18n::{t, tf};
use super::recipients::{Accept, as_recipient};
use super::{Window, label, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

/// Who an event invites, as its form's two fields hold them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Lists {
    required: String,
    optional: String,
}

impl Lists {
    /// Those an event has, by its `calendar.get`. Its organizer may be listed
    /// among them, and is no guest.
    fn of(details: &Value) -> Lists {
        let organizer = str_of(&details["organizer"], "addr").to_lowercase();
        let list = |optional: bool| {
            let guests = details["attendees"].as_array().into_iter().flatten();
            let guests: Vec<String> = guests
                .filter(|guest| (guest["optional"] == true) == optional)
                .filter(|guest| str_of(guest, "addr").to_lowercase() != organizer)
                .map(|guest| as_recipient(&str_of(guest, "name"), &str_of(guest, "addr")))
                .collect();
            guests.join(", ")
        };
        Lists {
            required: list(false),
            optional: list(true),
        }
    }

    /// The guests they name, as the core takes them, each once: someone in
    /// both is needed.
    fn guests(&self) -> Vec<Value> {
        let mut seen = HashSet::new();
        let mut guests = Vec::new();
        for (list, optional) in [(&self.required, false), (&self.optional, true)] {
            for entry in split_addresses(list) {
                let key = bare_address(&entry);
                if entry.trim().is_empty() || !seen.insert(key.clone()) {
                    continue;
                }
                let name = match address_name(&entry) {
                    name if name.to_lowercase() == key => String::new(),
                    name => name,
                };
                guests.push(json!({
                    "name": name,
                    "addr": address_as_written(&entry),
                    "optional": optional,
                }));
            }
        }
        guests
    }

    fn is_empty(&self) -> bool {
        self.guests().is_empty()
    }

    /// Whether both name the same people, each as needed or not.
    fn same(&self, other: &Lists) -> bool {
        let key = |lists: &Lists| -> HashSet<(String, bool)> {
            let guests = lists.guests().into_iter();
            guests
                .map(|guest| {
                    let address = str_of(&guest, "addr").to_lowercase();
                    (address, guest["optional"] == true)
                })
                .collect()
        };
        key(self) == key(other)
    }
}

/// The part of an event's form with its guests.
pub struct Guests {
    w: Weak<Window>,
    pub group: adw::PreferencesGroup,
    /// The event; empty for a new one.
    event: String,
    opened: Lists,
    required: Rc<Chips>,
    optional: Rc<Chips>,
    optional_row: adw::PreferencesRow,
    /// The mail accounts that can send, by their ids.
    accounts: Vec<String>,
    /// Chooses among them, where there is a choice.
    from: adw::ComboRow,
    /// Who sends, where there is none.
    note: gtk::Label,
    calendar: RefCell<String>,
    /// The mail account chosen to send from; empty for the usual one.
    send_from: RefCell<String>,
    /// The account they would go out from; empty until known.
    sender: RefCell<String>,
    invites: Cell<bool>,
    /// Counts the times who sends was asked, so that a late answer to one
    /// before is not taken.
    asked: Cell<u32>,
    quiet: Cell<bool>,
}

impl Guests {
    /// The guests of the event `id`, or of a new one, which `calendar` is to
    /// have. None where they aren't the user's to choose, or can't be read.
    pub async fn read(w: &Rc<Window>, item: &Value, calendar: &str) -> Option<Rc<Guests>> {
        if !w.core.offers("calendar.guestSender") {
            return None;
        }
        let opened = if item.is_null() {
            Lists::default()
        } else {
            if item["source"] != "event" {
                return None;
            }
            // The series' own: one date's guests are not changed alone.
            let params = json!({ "event_id": item["id"] });
            let details = w.core.call("calendar.get", params).await.ok()?;
            if details["event"].is_null() || details["organized_elsewhere"] == true {
                return None;
            }
            Lists::of(&details)
        };
        let this = Guests::new(w, str_of(item, "id"), calendar, opened);
        this.changed();
        Some(this)
    }

    fn new(w: &Rc<Window>, event: String, calendar: &str, opened: Lists) -> Rc<Guests> {
        let accounts = w.accounts.borrow();
        let accounts = accounts.iter().filter(|account| sendable(account));
        let (ids, emails): (Vec<String>, Vec<String>) = accounts
            .map(|account| (str_of(account, "id"), str_of(account, "email")))
            .unzip();
        let emails: Vec<&str> = emails.iter().map(String::as_str).collect();
        let from = adw::ComboRow::builder()
            .title(t("calendar.guests.sendFrom"))
            .use_subtitle(true)
            .model(&gtk::StringList::new(&emails))
            .visible(false)
            .build();
        let note = label("", &["caption"]);
        note.set_wrap(true);
        note.set_ellipsize(gtk::pango::EllipsizeMode::None);
        note.set_margin_top(6);
        note.set_visible(false);

        let together = Rc::<Fields>::default();
        let (required, optional) = (
            Chips::new(&opened.required, &together),
            Chips::new(&opened.optional, &together),
        );
        let group = adw::PreferencesGroup::new();
        group.add(&field_row(t("calendar.participants"), &required));
        let optional_row = field_row(t("calendar.optionalParticipants"), &optional);
        group.add(&optional_row);
        group.add(&from);
        group.add(&note);

        let this = Rc::new(Guests {
            w: Rc::downgrade(w),
            group,
            event,
            opened,
            required,
            optional,
            optional_row,
            accounts: ids,
            from,
            note,
            calendar: RefCell::new(calendar.to_string()),
            send_from: RefCell::default(),
            sender: RefCell::default(),
            invites: Cell::new(false),
            asked: Cell::new(0),
            quiet: Cell::new(false),
        });
        for field in [&this.required, &this.optional] {
            let weak = Rc::downgrade(&this);
            field.connect_changed(move || {
                if let Some(this) = weak.upgrade() {
                    this.changed();
                }
            });
            let taking = Rc::downgrade(field);
            let accept: Accept = Box::new(move |text| {
                if let Some(field) = taking.upgrade() {
                    field.accept(text);
                }
            });
            let weak = Rc::downgrade(&this);
            let account = move || {
                weak.upgrade()
                    .map(|this| this.account())
                    .unwrap_or_default()
            };
            w.suggest_recipients(&field.entry, account, Some(accept));
        }
        let weak = Rc::downgrade(&this);
        this.from.connect_selected_notify(move |from| {
            let Some(this) = weak.upgrade().filter(|this| !this.quiet.get()) else {
                return;
            };
            if let Some(account) = this.accounts.get(from.selected() as usize) {
                this.send_from.replace(account.clone());
                this.ask();
            }
        });
        this
    }

    /// The account whose contacts are suggested.
    fn account(&self) -> String {
        let sender = self.sender.borrow().clone();
        if sender.is_empty() {
            self.accounts.first().cloned().unwrap_or_default()
        } else {
            sender
        }
    }

    fn lists(&self) -> Lists {
        Lists {
            required: self.required.text(),
            optional: self.optional.text(),
        }
    }

    /// Everyone to invite, and the account to do it from, for the core. None
    /// while they are as the form was opened with: nobody hears of that.
    pub fn to_save(&self) -> Option<(Vec<Value>, String)> {
        let lists = self.lists();
        (!lists.same(&self.opened)).then(|| (lists.guests(), self.send_from.borrow().clone()))
    }

    /// The event is to go in another calendar, whose server may invite.
    pub fn set_calendar(self: &Rc<Self>, calendar: &str) {
        if self.calendar.replace(calendar.to_string()) != calendar && self.invites.get() {
            self.ask();
        }
    }

    /// The fields changed: with somebody in them, tell who will mail them.
    fn changed(self: &Rc<Self>) {
        let lists = self.lists();
        let invites = !lists.is_empty();
        self.optional_row
            .set_visible(invites || !lists.optional.is_empty());
        if self.invites.replace(invites) == invites {
            return;
        }
        if invites {
            self.ask();
        } else {
            self.asked.set(self.asked.get() + 1);
            self.from.set_visible(false);
            self.note.set_visible(false);
        }
    }

    fn ask(self: &Rc<Self>) {
        let asked = self.asked.get() + 1;
        self.asked.set(asked);
        let Some(w) = self.w.upgrade() else { return };
        let params = json!({
            "event_id": self.event,
            "calendar": *self.calendar.borrow(),
            "send_from": *self.send_from.borrow(),
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let sender = w.core.call("calendar.guestSender", params).await.ok();
            if let Some(this) = weak.upgrade().filter(|this| this.asked.get() == asked) {
                this.show_sender(sender.as_ref());
            }
        });
    }

    /// Show who would mail the guests; none when nobody can yet.
    fn show_sender(self: &Rc<Self>, sender: Option<&Value>) {
        let account = sender
            .map(|sender| str_of(sender, "account"))
            .unwrap_or_default();
        self.sender.replace(account.clone());
        let invited = !self.opened.is_empty();
        let shown = shown_sender(sender, &self.accounts, invited);
        if shown == Shown::Choice {
            let at = self.accounts.iter().position(|id| *id == account);
            if at.is_none() && self.send_from.borrow().is_empty() {
                // The usual account has to sign in again: one that can send
                // stands in.
                self.send_from.replace(self.accounts[0].clone());
                return self.ask();
            }
            self.quiet.set(true);
            self.from.set_selected(at.unwrap_or(0) as u32);
            self.quiet.set(false);
        }
        self.from.set_visible(shown == Shown::Choice);
        let note = match &shown {
            Shown::Choice => "",
            Shown::Note(note) => note,
            Shown::Nobody => t("calendar.guests.unavailable"),
        };
        self.note.set_label(note);
        self.note.set_visible(!note.is_empty());
        if shown == Shown::Nobody {
            self.note.remove_css_class("dim-label");
            self.note.add_css_class("error");
        } else {
            self.note.remove_css_class("error");
            self.note.add_css_class("dim-label");
        }
    }
}

/// How a form tells who mails an event's guests.
#[derive(Debug, PartialEq)]
enum Shown {
    /// One of several accounts, to choose.
    Choice,
    Note(String),
    Nobody,
}

/// `invited` is whether someone was before, from an account the event then
/// keeps.
fn shown_sender(sender: Option<&Value>, accounts: &[String], invited: bool) -> Shown {
    let Some(sender) = sender else {
        return Shown::Nobody;
    };
    let address = str_of(sender, "from");
    if sender["server"] == true {
        return Shown::Note(tf("calendar.guests.sentByServer", &[("address", &address)]));
    }
    let usable = accounts.contains(&str_of(sender, "account"));
    if !invited && (accounts.len() > 1 || !accounts.is_empty() && !usable) {
        return Shown::Choice;
    }
    Shown::Note(format!("{} {address}", t("calendar.guests.sendFrom")))
}

/// A row of the form with a field of guests under its name.
fn field_row(name: &str, field: &Rc<Chips>) -> adw::PreferencesRow {
    let named = label(name, &["caption", "dim-label"]);
    field
        .entry
        .update_property(&[gtk::accessible::Property::Label(name)]);
    let inside = gtk::Box::new(gtk::Orientation::Vertical, 0);
    inside.add_css_class("compose-field");
    inside.add_css_class("guest-field");
    inside.append(&named);
    inside.append(field.widget());
    adw::PreferencesRow::builder()
        .title(name)
        .child(&inside)
        .activatable(false)
        .focusable(false)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(required: &str, optional: &str) -> Lists {
        Lists {
            required: required.into(),
            optional: optional.into(),
        }
    }

    #[test]
    fn an_events_guests_are_read_without_its_organizer() {
        let details = json!({
            "organizer": { "name": "Me", "addr": "me@x.org" },
            "attendees": [
                { "name": "Me", "addr": "ME@x.org", "partstat": "accepted" },
                { "name": "Lee, Ann", "addr": "Ann@x.org", "partstat": "needs-action" },
                { "name": "", "addr": "bob@x.org", "optional": true },
            ],
        });
        let read = Lists::of(&details);
        assert_eq!(read, lists("\"Lee, Ann\" <Ann@x.org>", "bob@x.org"));
        assert_eq!(
            read.guests(),
            [
                json!({ "name": "Lee, Ann", "addr": "Ann@x.org", "optional": false }),
                json!({ "name": "", "addr": "bob@x.org", "optional": true }),
            ]
        );
        assert!(Lists::of(&Value::Null).is_empty());
    }

    #[test]
    fn someone_in_both_fields_is_needed() {
        let guests = lists("Ann <ann@x.org>", "ANN@x.org, bob").guests();
        assert_eq!(
            guests,
            [
                json!({ "name": "Ann", "addr": "ann@x.org", "optional": false }),
                // Not an address: left for the core to refuse.
                json!({ "name": "", "addr": "bob", "optional": true }),
            ]
        );
    }

    #[test]
    fn the_same_guests_are_no_change() {
        let opened = lists("Ann <ann@x.org>, bob@x.org", "");
        assert!(opened.same(&lists("bob@x.org, ANN@x.org, ", "")));
        assert!(!opened.same(&lists("ann@x.org", "bob@x.org")));
        assert!(!opened.same(&lists("ann@x.org", "")));
        assert!(!opened.same(&lists("", "")));
    }

    #[test]
    fn who_sends_is_told_or_chosen() {
        let one = ["a".to_string()];
        let two = ["a".to_string(), "b".to_string()];
        let here = json!({ "server": false, "from": "me@x.org", "account": "a" });
        let server = json!({ "server": true, "from": "me@x.org", "account": "" });
        let gone = json!({ "server": false, "from": "old@x.org", "account": "z" });
        let from = Shown::Note("Send invitations from me@x.org".into());
        assert_eq!(shown_sender(None, &two, false), Shown::Nobody);
        assert_eq!(shown_sender(Some(&here), &two, false), Shown::Choice);
        // It stays with the account that invited someone.
        assert_eq!(shown_sender(Some(&here), &two, true), from);
        assert_eq!(shown_sender(Some(&here), &one, false), from);
        // Another stands in for one that can't send.
        assert_eq!(shown_sender(Some(&gone), &one, false), Shown::Choice);
        assert!(matches!(
            shown_sender(Some(&server), &two, false),
            Shown::Note(note) if note.contains("server sends") && note.contains("me@x.org")
        ));
    }
}
