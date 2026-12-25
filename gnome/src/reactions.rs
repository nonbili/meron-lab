//! Reactions: an emoji on a message, mailed to everyone on it. As in Meron,
//! one goes out only once its Undo has passed, as mail can't be taken back.

use super::{Window, label, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// Those offered, as in Meron's other apps.
pub const EMOJI: [&str; 8] = ["👍", "❤️", "😂", "🎉", "😮", "😢", "🙏", "👀"];

/// One held back while it can be undone.
struct Waiting {
    id: String,
    emoji: String,
    timer: glib::SourceId,
    toast: glib::WeakRef<adw::Toast>,
}

/// The user's reactions made here.
#[derive(Default)]
pub struct Reactions {
    /// By message: shown at once, and until its Sent copy is read.
    own: RefCell<HashMap<String, Vec<String>>>,
    waiting: RefCell<Vec<Waiting>>,
    /// How many are on their way.
    sending: Cell<usize>,
    /// Whether one failed since this was last asked.
    failed: Cell<bool>,
    /// Where each message's reactions are shown.
    lines: RefCell<Vec<(Value, glib::WeakRef<gtk::Box>)>>,
}

impl Reactions {
    /// Whether any isn't out yet.
    pub fn held(&self) -> bool {
        !self.waiting.borrow().is_empty() || self.sending.get() > 0
    }

    fn set_own(&self, id: &str, emoji: &str, shown: bool) {
        let mut own = self.own.borrow_mut();
        let known = own.entry(id.to_string()).or_default();
        known.retain(|other| other != emoji);
        if shown {
            known.push(emoji.to_string());
        }
    }

    /// Whether the user reacted to `message` with `emoji`.
    fn has_own(&self, message: &Value, emoji: &str) -> bool {
        let own = self.own.borrow();
        let own = own
            .get(&str_of(message, "id"))
            .map_or(&[][..], Vec::as_slice);
        shown(message, own)
            .iter()
            .any(|(known, people)| known == emoji && people.iter().any(|name| name == YOU))
    }
}

const YOU: &str = "You";

/// The emoji on `message` with who reacted, each once, in the order they
/// came. `own` are the user's that the message doesn't have yet.
fn shown(message: &Value, own: &[String]) -> Vec<(String, Vec<String>)> {
    let mut all: Vec<(String, Vec<String>)> = Vec::new();
    let mut add = |emoji: &str, name: String| match all.iter_mut().find(|(known, _)| known == emoji)
    {
        Some((_, people)) => {
            if name != YOU || !people.contains(&name) {
                people.push(name);
            }
        }
        None => all.push((emoji.to_string(), vec![name])),
    };
    for reaction in message["reactions"].as_array().into_iter().flatten() {
        let name = match str_of(reaction, "from_name") {
            _ if reaction["outgoing"] == true => YOU.to_string(),
            name if name.is_empty() => str_of(reaction, "from_addr"),
            name => name,
        };
        add(&str_of(reaction, "emoji"), name);
    }
    for emoji in own {
        add(emoji, YOU.to_string());
    }
    all
}

impl Window {
    /// The emoji people reacted to `message` with; who did is in the tooltip.
    pub fn reaction_line(&self, message: &Value) -> gtk::Box {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        self.draw_reactions(message, &line);
        let mut lines = self.reactions.lines.borrow_mut();
        lines.retain(|(_, line)| line.upgrade().is_some());
        lines.push((message.clone(), line.downgrade()));
        line
    }

    fn draw_reactions(&self, message: &Value, line: &gtk::Box) {
        while let Some(old) = line.first_child() {
            line.remove(&old);
        }
        let own = self.reactions.own.borrow();
        let own = own
            .get(&str_of(message, "id"))
            .map_or(&[][..], Vec::as_slice);
        let all = shown(message, own);
        line.set_visible(!all.is_empty());
        for (emoji, people) in all {
            let text = match people.len() {
                1 => emoji.clone(),
                n => format!("{emoji} {n}"),
            };
            let chip = label(&text, &["reaction"]);
            let names = people.join(", ");
            chip.set_tooltip_text(Some(&names));
            chip.update_property(&[gtk::accessible::Property::Label(&format!(
                "{emoji} {names}"
            ))]);
            line.append(&chip);
        }
    }

    fn redraw_reactions(&self, id: &str) {
        let lines: Vec<(Value, gtk::Box)> = self
            .reactions
            .lines
            .borrow()
            .iter()
            .filter(|(message, _)| str_of(message, "id") == id)
            .filter_map(|(message, line)| Some((message.clone(), line.upgrade()?)))
            .collect();
        for (message, line) in lines {
            self.draw_reactions(&message, &line);
        }
    }

    /// The emoji to react to `message` with, for the top of its menu.
    pub fn reaction_picker(self: &Rc<Self>, message: &Value, menu: &gtk::Popover) -> gtk::Box {
        let react = {
            let (w, message, menu) = (Rc::downgrade(self), message.clone(), menu.downgrade());
            Rc::new(move |emoji: &str| {
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                if let Some(w) = w.upgrade() {
                    w.react(&message, emoji);
                }
            })
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let mut buttons = Vec::new();
        for emoji in EMOJI {
            let button = gtk::Button::builder()
                .label(emoji)
                .css_classes(["flat", "circular"])
                .build();
            button.update_property(&[gtk::accessible::Property::Label(&format!(
                "React with {emoji}"
            ))]);
            let react = react.clone();
            button.connect_clicked(move |_| react(emoji));
            row.append(&button);
            buttons.push((emoji, button.downgrade()));
        }
        let all = gtk::EmojiChooser::new();
        all.connect_emoji_picked(move |_, emoji| react(emoji));
        let more = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("More Emoji")
            .popover(&all)
            .css_classes(["flat", "circular"])
            .build();
        row.append(&more);
        let (w, of) = (Rc::downgrade(self), message.clone());
        menu.connect_show(move |_| {
            let Some(w) = w.upgrade() else { return };
            for (emoji, button) in &buttons {
                if let Some(button) = button.upgrade() {
                    button.set_sensitive(!w.reactions.has_own(&of, emoji));
                }
            }
        });
        let note = label(
            "Sent as an email to everyone on this message",
            &["caption", "dim-label"],
        );
        note.set_margin_start(8);
        note.set_margin_bottom(4);
        let picker = gtk::Box::new(gtk::Orientation::Vertical, 4);
        picker.append(&row);
        picker.append(&note);
        picker.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        picker
    }

    fn react(self: &Rc<Self>, message: &Value, emoji: &str) {
        if self.reactions.has_own(message, emoji) {
            return;
        }
        let id = str_of(message, "id");
        self.reactions.set_own(&id, emoji, true);
        self.redraw_reactions(&id);
        // The core notes the message, so archiving it meanwhile doesn't stop
        // the reaction. Whatever is wrong, sending it says so.
        let (w, params) = (
            self.clone(),
            json!({ "message": id, "emoji": emoji, "prepare": true }),
        );
        glib::spawn_future_local(async move {
            let _ = w.core.call("mail.react", params).await;
        });
        let (undoing, of, with) = (Rc::downgrade(self), id.clone(), emoji.to_string());
        // Over the window reacted in, which stays.
        let place = self.beside.front().map(|(_, toasts)| toasts);
        let place = place.unwrap_or_else(|| self.toasts.clone());
        let toast = self.offer_undo(&place, &format!("Reacting with {emoji}"), move || {
            if let Some(w) = undoing.upgrade()
                && w.stop_waiting(&of, &with)
            {
                w.reactions.set_own(&of, &with, false);
                w.redraw_reactions(&of);
            }
        });
        let (w, of, with) = (Rc::downgrade(self), id.clone(), emoji.to_string());
        let wait = Duration::from_secs(super::triage::UNDO_SECONDS.into());
        let timer = glib::timeout_add_local_once(wait, move || {
            if let Some(w) = w.upgrade() {
                w.send_waiting(&of, &with);
            }
        });
        self.reactions.waiting.borrow_mut().push(Waiting {
            id,
            emoji: emoji.to_string(),
            timer,
            toast: toast.downgrade(),
        });
    }

    /// Hold a reaction back no more. Whether it still was.
    fn stop_waiting(&self, id: &str, emoji: &str) -> bool {
        let mut waiting = self.reactions.waiting.borrow_mut();
        let at = waiting
            .iter()
            .position(|one| one.id == id && one.emoji == emoji);
        let Some(one) = at.map(|at| waiting.remove(at)) else {
            return false;
        };
        drop(waiting);
        // Run out already where it is what sends it.
        if glib::MainContext::default()
            .find_source_by_id(&one.timer)
            .is_some()
        {
            one.timer.remove();
        }
        if let Some(toast) = one.toast.upgrade() {
            toast.dismiss();
        }
        true
    }

    fn send_waiting(self: &Rc<Self>, id: &str, emoji: &str) {
        if !self.stop_waiting(id, emoji) {
            return;
        }
        let (w, id, emoji) = (self.clone(), id.to_string(), emoji.to_string());
        let reactions = &self.reactions;
        reactions.sending.set(reactions.sending.get() + 1);
        glib::spawn_future_local(async move {
            let params = json!({ "message": id, "emoji": emoji });
            let sent = w.core.call("mail.react", params).await;
            w.reactions.sending.set(w.reactions.sending.get() - 1);
            if let Err(err) = sent {
                w.reactions.failed.set(true);
                w.reactions.set_own(&id, &emoji, false);
                w.redraw_reactions(&id);
                w.say(&format!("Couldn't send your reaction: {err}"));
            }
        });
    }

    /// Send those held back now, and wait for all to be out, before the app
    /// goes. False when one failed, and the user has yet to read why.
    pub async fn settle_reactions(self: &Rc<Self>) -> bool {
        self.reactions.failed.set(false);
        let waiting: Vec<(String, String)> = self
            .reactions
            .waiting
            .borrow()
            .iter()
            .map(|one| (one.id.clone(), one.emoji.clone()))
            .collect();
        for (id, emoji) in waiting {
            self.send_waiting(&id, &emoji);
        }
        while self.reactions.sending.get() > 0 {
            glib::timeout_future(Duration::from_millis(50)).await;
        }
        !self.reactions.failed.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_emoji_is_shown_once_with_who_reacted() {
        let message = json!({ "reactions": [
            { "emoji": "👍", "from_name": "Ada", "from_addr": "ada@example.org" },
            { "emoji": "🎉", "from_name": "", "from_addr": "bo@example.org" },
            { "emoji": "👍", "from_name": "Me", "from_addr": "me@example.org", "outgoing": true },
        ]});
        let own = ["👍".to_string(), "👀".to_string()];
        let people = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let expected: Vec<(String, Vec<String>)> = vec![
            ("👍".into(), people(&["Ada", "You"])),
            ("🎉".into(), people(&["bo@example.org"])),
            ("👀".into(), people(&["You"])),
        ];
        assert_eq!(shown(&message, &own), expected);
        assert!(shown(&json!({}), &[]).is_empty());
    }

    #[test]
    fn one_undone_is_the_users_no_more() {
        let (reactions, message) = (Reactions::default(), json!({ "id": "a#INBOX#1" }));
        reactions.set_own("a#INBOX#1", "👍", true);
        assert!(reactions.has_own(&message, "👍"));
        assert!(!reactions.has_own(&message, "👀"));
        reactions.set_own("a#INBOX#1", "👍", false);
        assert!(!reactions.has_own(&message, "👍"));
    }
}
