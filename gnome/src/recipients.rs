//! Suggestions while recipients are typed: people written with before, and
//! those in the address books.

use super::{Window, label, str_of};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const SHOWN: usize = 8;

/// Where the recipient being typed at `cursor` begins and ends, in
/// characters: between the commas around it, but not one inside a quoted name.
fn token_at(text: &str, cursor: usize) -> (usize, usize) {
    let (mut start, mut end, mut quoted) = (0, text.chars().count(), false);
    for (at, char) in text.chars().enumerate() {
        match char {
            '"' => quoted = !quoted,
            // Pasted lists may have one to a line.
            ',' | ';' | '\t' | '\r' | '\n' if !quoted || char.is_whitespace() => {
                quoted = false;
                if at >= cursor {
                    end = at;
                    break;
                }
                start = at + 1;
            }
            _ => {}
        }
    }
    (start, end)
}

/// A person as a recipient field names them.
pub fn as_recipient(name: &str, addr: &str) -> String {
    let name = name.replace(['\r', '\n'], " ");
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case(addr) {
        return addr.to_string();
    }
    // What would end or change the name goes in quotes.
    if name.contains(|c: char| ",;<>()[]:\\\"@".contains(c)) {
        let name = name.replace('\\', "\\\\").replace('"', "\\\"");
        return format!("\"{name}\" <{addr}>");
    }
    format!("{name} <{addr}>")
}

/// `text` with `recipient` in place of the one typed at `cursor`, and where
/// the cursor goes: behind it, ready for the next.
fn complete(text: &str, cursor: usize, recipient: &str) -> (String, usize) {
    let (start, end) = token_at(text, cursor);
    let before: String = text.chars().take(start).collect();
    let after: String = text.chars().skip(end).collect();
    let after = after.trim_start_matches([',', ';', ' ', '\t', '\r', '\n']);
    let mut done = before.trim_end().to_string();
    if !done.is_empty() {
        // A line break or a tab stood between them.
        if !done.ends_with([',', ';']) {
            done.push(',');
        }
        done.push(' ');
    }
    done.push_str(recipient);
    done.push_str(", ");
    let at = done.chars().count();
    done.push_str(after);
    (done, at)
}

/// The people to offer for `query`. None once someone among them is typed out:
/// another whose address only contains theirs would take their place.
fn offered(people: Vec<Value>, query: &str) -> Vec<Value> {
    let typed_out = |person: &Value| {
        let (name, addr) = (str_of(person, "name"), str_of(person, "addr"));
        addr.eq_ignore_ascii_case(query) || as_recipient(&name, &addr) == query
    };
    if people.iter().any(typed_out) {
        return Vec::new();
    }
    people
        .into_iter()
        .filter(|person| !str_of(person, "addr").is_empty())
        .collect()
}

impl Window {
    // feature: compose.recipients
    /// Suggest people as `entry` is typed in. `account` names the one that
    /// the message goes out from.
    pub fn suggest_recipients(
        self: &Rc<Self>,
        entry: &adw::EntryRow,
        account: impl Fn() -> String + 'static,
    ) {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .css_classes(["navigation-sidebar"])
            .build();
        let popover = gtk::Popover::builder()
            .child(&list)
            .has_arrow(false)
            .autohide(false)
            .can_focus(false)
            .halign(gtk::Align::Start)
            .position(gtk::PositionType::Bottom)
            .build();
        popover.set_parent(entry);
        let closing = popover.clone();
        entry.connect_destroy(move |_| closing.unparent());

        let found: Rc<RefCell<Vec<String>>> = Rc::default();
        // Set while a suggestion is put in, which is no typing.
        let quiet = Rc::new(Cell::new(false));
        let take = {
            let (entry, popover) = (entry.downgrade(), popover.downgrade());
            let (found, quiet) = (found.clone(), quiet.clone());
            Rc::new(move |index: usize| {
                let (Some(entry), Some(popover)) = (entry.upgrade(), popover.upgrade()) else {
                    return;
                };
                let Some(recipient) = found.borrow().get(index).cloned() else {
                    return;
                };
                let cursor = entry.position().max(0) as usize;
                let (text, at) = complete(&entry.text(), cursor, &recipient);
                quiet.set(true);
                entry.set_text(&text);
                quiet.set(false);
                entry.set_position(at as i32);
                popover.popdown();
            })
        };
        let taking = take.clone();
        list.connect_row_activated(move |_, row| taking(row.index() as usize));

        let round = Rc::new(Cell::new(0u32));
        // The round the list was filled in.
        let listed = Rc::new(Cell::new(0u32));
        let (latest, listing) = (round.clone(), listed.clone());
        let (w, shown, rows) = (Rc::downgrade(self), popover.downgrade(), list.downgrade());
        let filled = found.clone();
        let account = Rc::new(account);
        entry.connect_changed(move |entry| {
            round.set(round.get().wrapping_add(1));
            let Some(popover) = shown.upgrade() else {
                return;
            };
            if quiet.get() {
                return;
            }
            let (this, rounds, listing) = (round.get(), round.clone(), listing.clone());
            let (w, rows, filled) = (w.clone(), rows.clone(), filled.clone());
            let (entry, account) = (entry.downgrade(), account.clone());
            glib::spawn_future_local(async move {
                // Once typing pauses, and only for the latest text.
                glib::timeout_future(Duration::from_millis(120)).await;
                let (Some(w), Some(entry)) = (w.upgrade(), entry.upgrade()) else {
                    return;
                };
                if rounds.get() != this {
                    return;
                }
                let text = entry.text();
                let (start, end) = token_at(&text, entry.position().max(0) as usize);
                let query: String = text.chars().skip(start).take(end - start).collect();
                let query = query.trim().to_string();
                let typing = entry
                    .delegate()
                    .is_some_and(|text| text.has_focus() || text.is_focus());
                if query.is_empty() || !typing {
                    popover.popdown();
                    return;
                }
                let params = json!({
                    "account": account(),
                    "query": query,
                    "limit": SHOWN,
                    "from": w.prefs.suggests_from(),
                });
                let people = match w.core.call("mail.suggestContacts", params).await {
                    Ok(result) => result["contacts"].as_array().cloned().unwrap_or_default(),
                    Err(_) => Vec::new(),
                };
                let Some(rows) = rows.upgrade().filter(|_| rounds.get() == this) else {
                    return;
                };
                let people = offered(people, &query);
                listing.set(this);
                filled.replace(
                    people
                        .iter()
                        .map(|person| {
                            as_recipient(&str_of(person, "name"), &str_of(person, "addr"))
                        })
                        .collect(),
                );
                rows.remove_all();
                for person in &people {
                    let (name, addr) = (str_of(person, "name"), str_of(person, "addr"));
                    let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                    if !name.is_empty() {
                        line.append(&label(&name, &[]));
                    }
                    line.append(&label(&addr, &["dim-label"]));
                    rows.append(&line);
                }
                if people.is_empty() {
                    popover.popdown();
                } else {
                    rows.select_row(rows.row_at_index(0).as_ref());
                    popover.popup();
                }
            });
        });

        // The keys that move through the list, taken before the entry's own.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (shown, rows) = (popover.downgrade(), list.downgrade());
        keys.connect_key_pressed(move |_, key, _, state| {
            let (Some(popover), Some(rows)) = (shown.upgrade(), rows.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            // Ctrl+Enter sends.
            if !popover.is_visible() || state.contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            let at = rows.selected_row().map_or(0, |row| row.index());
            match key {
                // Typed on since: these were found for other letters.
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab
                    if listed.get() != latest.get() =>
                {
                    popover.popdown();
                    return glib::Propagation::Proceed;
                }
                gdk::Key::Down | gdk::Key::Up => {
                    let next = if key == gdk::Key::Down {
                        at + 1
                    } else {
                        at - 1
                    };
                    if let Some(row) = rows.row_at_index(next.max(0)) {
                        rows.select_row(Some(&row));
                    }
                }
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab => take(at as usize),
                gdk::Key::Escape => popover.popdown(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
        let leave = gtk::EventControllerFocus::new();
        let shown = popover.downgrade();
        leave.connect_leave(move |_| {
            if let Some(popover) = shown.upgrade() {
                popover.popdown();
            }
        });
        entry.add_controller(leave);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_recipient_being_typed() {
        assert_eq!(token_at("bob", 3), (0, 3));
        assert_eq!(token_at("a@x.org, bo", 11), (8, 11));
        assert_eq!(token_at("bo, a@x.org", 2), (0, 2));
        // The comma in a quoted name doesn't end it.
        assert_eq!(token_at("\"Doe, Jo\" <j@x.org>, c", 22), (20, 22));
    }

    #[test]
    fn puts_the_person_in_its_place() {
        let (text, at) = complete("a@x.org, bo", 11, "Bob <b@x.org>");
        assert_eq!(text, "a@x.org, Bob <b@x.org>, ");
        assert_eq!(at, text.chars().count());
        let (text, _) = complete("bo, a@x.org", 2, "b@x.org");
        assert_eq!(text, "b@x.org, a@x.org");
    }

    #[test]
    fn a_name_typed_under_a_pasted_list_leaves_it() {
        assert_eq!(token_at("a@x.org\nbo", 10), (8, 10));
        assert_eq!(token_at("a@x.org\tbo, c@x.org", 10), (8, 10));
        let (text, _) = complete("a@x.org\nbo", 10, "Bob <b@x.org>");
        assert_eq!(text, "a@x.org, Bob <b@x.org>, ");
    }

    #[test]
    fn nobody_takes_the_place_of_one_typed_out() {
        let people = || {
            vec![
                json!({ "name": "Ann", "addr": "ann@x.org" }),
                json!({ "name": "", "addr": "mary-ann@x.org" }),
            ]
        };
        assert_eq!(offered(people(), "ann").len(), 2);
        assert!(offered(people(), "Ann@x.org").is_empty());
        assert!(offered(people(), "Ann <ann@x.org>").is_empty());
    }

    #[test]
    fn quotes_a_name_that_needs_it() {
        assert_eq!(as_recipient("", "b@x.org"), "b@x.org");
        assert_eq!(as_recipient("Bob", "b@x.org"), "Bob <b@x.org>");
        assert_eq!(as_recipient("Doe, Jo", "j@x.org"), "\"Doe, Jo\" <j@x.org>");
    }
}
