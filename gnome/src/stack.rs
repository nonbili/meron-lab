//! Meron's "Traditional" layout of a conversation: its messages one under the
//! other, each as wide as the conversation, and closed to a line but for the
//! newest and those not read yet. A closed one is opened with a click, an
//! open one closed with a click on its head.

use super::i18n::{t, tf};
use super::reader::{is_draft, sender_name, split_at_utf16};
use super::{label, long_date, str_of};
use crate::compose::{address_name, split_addresses};
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// How much of a closed message its line has, as in Meron.
const PREVIEW_CHARS: usize = 200;

/// A message's look in the stack, open.
pub const STACKED: &str = "stacked";

/// Which messages of a conversation are open.
pub struct Stack {
    /// Open unless closed: the newest, even once another follows it, and what
    /// was unread when the conversation was opened.
    open_first: RefCell<HashSet<String>>,
    /// What the reader opened or closed, by message.
    chosen: RefCell<HashMap<String, bool>>,
    rows: RefCell<Vec<(String, glib::WeakRef<gtk::Box>)>>,
}

impl Stack {
    pub fn new(messages: &[Value]) -> Stack {
        let unread = messages
            .iter()
            .filter(|message| message["unread"] == true)
            .map(|message| str_of(message, "id"));
        Stack {
            open_first: RefCell::new(unread.collect()),
            chosen: RefCell::default(),
            rows: RefCell::default(),
        }
    }

    /// The newest of `messages` is open, and stays so. So is a draft, which
    /// may follow it.
    pub fn arrived(&self, messages: &[Value]) {
        let (drafts, sent): (Vec<_>, Vec<_>) =
            messages.iter().partition(|message| is_draft(message));
        let open = drafts.into_iter().chain(sent.last().copied());
        self.open_first
            .borrow_mut()
            .extend(open.map(|message| str_of(message, "id")));
    }

    /// Its messages are drawn in this order now, some of them kept from before.
    pub fn arrange(&self, order: &[String]) {
        let mut rows = self.rows.borrow_mut();
        rows.retain(|(id, row)| order.contains(id) && row.upgrade().is_some());
        rows.sort_by_key(|(id, _)| order.iter().position(|of| of == id));
    }

    pub fn is_open(&self, id: &str) -> bool {
        let chosen = self.chosen.borrow().get(id).copied();
        chosen.unwrap_or_else(|| self.open_first.borrow().contains(id))
    }

    /// `message`'s place in the stack: `row`, which shows it whole, or its
    /// line. It is open while `row` is visible, whoever shows it.
    pub fn place(self: &std::rc::Rc<Self>, message: &Value, row: &gtk::Box) -> gtk::Box {
        let id = str_of(message, "id");
        row.add_css_class(STACKED);
        row.set_halign(gtk::Align::Fill);
        if let Some(card) = row.last_child().and_downcast::<gtk::Box>() {
            card.set_hexpand(true);
            if let Some(head) = card.first_child().and_downcast::<gtk::Box>() {
                name_in(&head, row, message);
                self.close_from(&head, row, message);
            }
        }

        let line = summary(message);
        let whole = row.downgrade();
        line.connect_clicked(move |_| {
            if let Some(whole) = whole.upgrade() {
                whole.set_visible(true);
            }
        });
        row.set_visible(self.is_open(&id));
        row.bind_property("visible", &line, "visible")
            .invert_boolean()
            .sync_create()
            .build();
        let (stack, of) = (std::rc::Rc::downgrade(self), id.clone());
        row.connect_visible_notify(move |row| {
            if let Some(stack) = stack.upgrade() {
                stack
                    .chosen
                    .borrow_mut()
                    .insert(of.clone(), row.is_visible());
            }
        });
        let mut rows = self.rows.borrow_mut();
        rows.retain(|(of, row)| *of != id && row.upgrade().is_some());
        rows.push((id, row.downgrade()));

        let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
        place.append(&line);
        place.append(row);
        place
    }

    /// A click on an open message's head closes it. Its buttons keep theirs.
    fn close_from(&self, head: &gtk::Box, row: &gtk::Box, message: &Value) {
        // The date it has no heading for here.
        let mut child = head.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if let Some(time) = widget.downcast_ref::<gtk::Label>()
                && time.hexpands()
            {
                time.set_label(&long_date(message["date"].as_i64().unwrap_or(0)));
            }
        }
        head.set_tooltip_text(Some(t("chat.collapseMessage")));
        let click = gtk::GestureClick::new();
        let row = row.downgrade();
        click.connect_released(move |_, presses, _, _| {
            if let Some(row) = row.upgrade().filter(|_| presses == 1) {
                row.set_visible(false);
            }
        });
        head.add_controller(click);
    }

    fn shown(&self) -> Vec<gtk::Box> {
        let rows = self.rows.borrow();
        rows.iter().filter_map(|(_, row)| row.upgrade()).collect()
    }

    pub fn is_several(&self) -> bool {
        self.shown().len() > 1
    }

    pub fn any_closed(&self) -> bool {
        self.shown().iter().any(|row| !row.is_visible())
    }

    /// Open every message, or close all but the newest: one of only lines
    /// has nothing to read.
    pub fn show_all(&self, open: bool) {
        let rows = self.shown();
        let newest = rows.len().saturating_sub(1);
        for (at, row) in rows.iter().enumerate() {
            row.set_visible(open || at == newest);
        }
    }
}

/// Say in an open message's head who wrote it and to whom, beside their
/// picture, whoever wrote it: a letter, rather than one side of a chat.
fn name_in(head: &gtk::Box, row: &gtk::Box, message: &Value) {
    head.add_css_class("stacked-head");
    // What a bubble says of it.
    let mut child = head.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if let Ok(said) = widget.downcast::<gtk::Label>()
            && !said.hexpands()
            && !said.has_css_class("accent")
        {
            head.remove(&said);
        }
    }
    let name = sender_name(message);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.append(&label(&name, &["heading"]));
    let address = str_of(message, "from_addr");
    if !address.is_empty() && address != name {
        line.append(&label(&address, &["caption", "dim-label"]));
    }
    let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
    names.set_valign(gtk::Align::Center);
    names.append(&line);
    let to: Vec<String> = ["to", "cc"]
        .iter()
        .flat_map(|key| split_addresses(&str_of(message, key)))
        .map(|entry| address_name(&entry))
        .collect();
    if !to.is_empty() {
        names.append(&label(
            &tf("chat.toRecipients", &[("recipients", &to.join(", "))]),
            &["caption", "dim-label"],
        ));
    }
    head.prepend(&names);
    let avatar = match row.first_child().and_downcast::<adw::Avatar>() {
        Some(avatar) => {
            row.remove(&avatar);
            avatar
        }
        None => crate::avatar::new(32, Some(&name), true),
    };
    avatar.set_valign(gtk::Align::Center);
    head.prepend(&avatar);
}

/// Open the message `widget` is in, when it is closed to a line.
pub fn open_around(widget: &impl IsA<gtk::Widget>) {
    let mut around = widget.parent();
    while let Some(parent) = around {
        if parent.has_css_class(STACKED) {
            parent.set_visible(true);
            return;
        }
        around = parent.parent();
    }
}

/// How a message begins, on one line.
fn preview(message: &Value) -> String {
    let body = str_of(message, "body");
    // Without the message it answers, if it says anything of its own.
    let own = message["body_quote_start"]
        .as_u64()
        .and_then(|at| split_at_utf16(&body, at as usize))
        .map(|(own, _)| own.to_string());
    let text = [own, Some(str_of(message, "preview"))]
        .into_iter()
        .flatten()
        .find(|text| !text.trim().is_empty())
        .unwrap_or(body);
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(PREVIEW_CHARS).collect()
}

/// A closed message: who, how it begins, and when.
fn summary(message: &Value) -> gtk::Button {
    let name = sender_name(message);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    line.append(&crate::avatar::new(24, Some(&name), true));
    let who = label(&name, &["heading"]);
    who.set_ellipsize(gtk::pango::EllipsizeMode::End);
    who.set_max_width_chars(20);
    line.append(&who);
    let begins = label(&preview(message), &["dim-label"]);
    begins.set_ellipsize(gtk::pango::EllipsizeMode::End);
    begins.set_hexpand(true);
    line.append(&begins);
    line.append(&label(
        &long_date(message["date"].as_i64().unwrap_or(0)),
        &["caption", "dim-label"],
    ));
    gtk::Button::builder()
        .child(&line)
        .tooltip_text(t("kanban.actions.expand"))
        .css_classes(["stacked-line"])
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_newest_and_the_unread_are_open() {
        let mut messages = vec![
            json!({ "id": "a" }),
            json!({ "id": "b", "unread": true }),
            json!({ "id": "c" }),
        ];
        let stack = Stack::new(&messages);
        stack.arrived(&messages);
        let open = |stack: &Stack| ["a", "b", "c", "d"].map(|id| stack.is_open(id));
        assert_eq!(open(&stack), [false, true, true, false]);
        // Read, or followed by another, they don't close under the reader.
        messages[1]["unread"] = json!(false);
        messages.push(json!({ "id": "d" }));
        stack.arrived(&messages);
        assert_eq!(open(&stack), [false, true, true, true]);
        // One's own draft after it doesn't close the newest.
        let written = Stack::new(&[]);
        written.arrived(&[
            json!({ "id": "a" }),
            json!({ "id": "b" }),
            json!({ "id": "c", "folder_role": "drafts" }),
        ]);
        assert_eq!(open(&written), [false, true, true, false]);
        // What the reader chose goes first.
        stack.chosen.borrow_mut().insert("c".to_string(), false);
        assert!(!stack.is_open("c"));
    }

    #[test]
    fn a_line_says_how_the_message_begins() {
        let message = json!({ "preview": " ", "body": "One\n\n  two " });
        assert_eq!(preview(&message), "One two");
        let answer =
            json!({ "preview": "Yes. On", "body": "Yes.\nOn Friday", "body_quote_start": 5 });
        assert_eq!(preview(&answer), "Yes.");
        let long = json!({ "preview": "a".repeat(500) });
        assert_eq!(preview(&long).len(), PREVIEW_CHARS);
    }
}
