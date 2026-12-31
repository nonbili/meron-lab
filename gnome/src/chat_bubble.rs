//! One message of a chat as a bubble, and what can be done with it.

use super::chat_media::{media_view, quoted_picture};
use super::chat_pane::{Pane, id_of};
use super::chat_text::{is_safe_link, text_view};
use super::chats::{self, kind_text, masked_text, message_text, notice_text, or_unknown};
use super::i18n::{t, tf};
use super::{Window, ask, label, menus, str_of};
use adw::prelude::*;
use chrono::{Local, TimeZone};
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::rc::Rc;

/// How much of a message a question about it shows.
const ASKED: usize = 200;

fn time_of(message: &Value) -> String {
    let ms = message["date"].as_i64().unwrap_or_default();
    let at = Local.timestamp_millis_opt(ms).single();
    at.map(|at| super::region::time(at.time()))
        .unwrap_or_default()
}

/// Whose a message is, as its reader is told.
pub fn sender_of(message: &Value) -> String {
    if message["outgoing"] == true {
        t("chats.you").to_string()
    } else {
        or_unknown(&str_of(message, "sender_name"))
    }
}

/// What a quoted message says in a line, or what it is when it has no words.
fn quote_text(quote: &Value) -> String {
    let text = str_of(quote, "text");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        kind_text(&str_of(quote, "kind")).to_string()
    } else {
        text
    }
}

/// How far a message of one's own got, as an icon and in words.
fn state_mark(message: &Value) -> Option<(&'static str, &'static str)> {
    if message["outgoing"] != true {
        return None;
    }
    Some(match message["state"].as_str() {
        Some("pending") => (
            "document-open-recent-symbolic",
            t("composer.status.sending"),
        ),
        Some("failed") => ("dialog-error-symbolic", t("chats.failed")),
        Some("uncertain") => ("dialog-error-symbolic", t("chats.uncertain")),
        _ if message["seen"] == true => ("meron-seen-symbolic", t("chats.seen")),
        _ => ("object-select-symbolic", t("chats.sent")),
    })
}

fn is_stuck(message: &Value) -> bool {
    matches!(message["state"].as_str(), Some("failed" | "uncertain"))
}

/// What can be done with a message. What the chat allows and the account can
/// decides it, and how far the message got.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Act {
    Reply,
    Thread,
    Forward,
    Copy,
    Edit,
    DeleteForMe,
    DeleteForEveryone,
    Discard,
}

impl Act {
    fn icon(self) -> &'static str {
        match self {
            Act::Reply => "mail-reply-sender-symbolic",
            Act::Thread => "chat-message-new-symbolic",
            Act::Forward => "mail-forward-symbolic",
            Act::Copy => "edit-copy-symbolic",
            Act::Edit => "document-edit-symbolic",
            Act::DeleteForMe | Act::DeleteForEveryone | Act::Discard => "user-trash-symbolic",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Act::Reply => t("chat.actions.reply"),
            Act::Thread => t("chats.replyInThread"),
            Act::Forward => t("chats.forward"),
            Act::Copy => t("chats.copy"),
            Act::Edit => t("buttons.edit"),
            Act::DeleteForMe => t("chats.deleteForMe"),
            Act::DeleteForEveryone => t("chats.deleteForEveryone"),
            Act::Discard => t("chats.discard"),
        }
    }
}

/// Whether the service still takes a change of a message, by when it stops
/// taking them, if it ever does.
fn in_time(message: &Value, until: &str) -> bool {
    let now = glib::real_time() / 1000;
    message[until].as_i64().is_none_or(|until| now < until)
}

fn acts(can: impl Fn(&str) -> bool, paused: bool, in_thread: bool, message: &Value) -> Vec<Act> {
    let sent = message["state"] == "ok";
    let outgoing = message["outgoing"] == true;
    let has_text = !message_text(message).is_empty();
    let has_thread = !str_of(message, "thread").is_empty() && !in_thread;
    let deletes = if outgoing {
        can("can_delete") && in_time(message, "delete_until")
    } else {
        can("can_delete_others")
    };
    [
        (Act::Reply, can("can_send") && can("can_reply") && sent),
        (Act::Thread, has_thread && can("can_send") && sent),
        (Act::Forward, message["can_forward"] == true && !paused),
        (Act::Copy, has_text),
        (
            Act::Edit,
            can("can_edit")
                && in_time(message, "edit_until")
                && outgoing
                && message["forwarded"] != true
                && sent
                && has_text,
        ),
        (Act::DeleteForMe, sent && can("can_delete_for_me")),
        (Act::DeleteForEveryone, sent && deletes),
        (Act::Discard, is_stuck(message)),
    ]
    .into_iter()
    .filter_map(|(act, offered)| offered.then_some(act))
    .collect()
}

impl Pane {
    /// A message as it is drawn; `first` of its turn.
    pub fn bubble(self: &Rc<Self>, message: &Value, first: bool) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("chat-row");
        let sender = sender_of(message);
        if message["notice"].is_object() {
            let says = label(&notice_text(&message["notice"], &sender), &[]);
            says.add_css_class("caption");
            says.add_css_class("dim-label");
            says.set_wrap(true);
            says.set_ellipsize(gtk::pango::EllipsizeMode::None);
            says.set_xalign(0.5);
            says.set_hexpand(true);
            says.set_justify(gtk::Justification::Center);
            row.append(&says);
            return row;
        }
        let outgoing = message["outgoing"] == true;
        if first {
            row.add_css_class("first");
        }
        let side = if outgoing {
            gtk::Align::End
        } else {
            gtk::Align::Start
        };
        let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
        column.set_hexpand(true);
        let shows_sender = !outgoing && self.chat.borrow()["kind"] == "group";
        if shows_sender {
            row.append(&self.sender_picture(message, &sender, first));
            if first {
                column.append(&self.sender_name(message, &sender));
            }
        }
        let card = self.card(message, &sender);
        card.set_halign(side);
        card.add_css_class(if outgoing { "bubble-out" } else { "bubble-in" });
        column.append(&card);

        if self.thread.is_empty()
            && !str_of(message, "thread").is_empty()
            && let Some(says) = thread_line(message)
        {
            let thread = gtk::Button::builder()
                .label(says)
                .halign(side)
                .css_classes(["flat", "caption", "accent", "chat-thread"])
                .build();
            let (this, message) = (Rc::downgrade(self), message.clone());
            thread.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.act(Act::Thread, &message);
                }
            });
            column.append(&thread);
        }
        if let Some(reactions) = self.reactions(message) {
            reactions.set_halign(side);
            column.append(&reactions);
        }
        if is_stuck(message) {
            let stuck = self.stuck(message);
            stuck.set_halign(side);
            column.append(&stuck);
        }
        // Room on the other side, by which it shows whose the message is.
        if outgoing {
            row.set_margin_start(56);
        } else {
            row.set_margin_end(56);
        }
        row.append(&column);
        row
    }

    fn sender_picture(&self, message: &Value, sender: &str, first: bool) -> gtk::Box {
        let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
        place.set_size_request(28, -1);
        if first && let Some(w) = self.window() {
            place.append(&w.chat_avatar(sender, &str_of(message, "sender_avatar"), 28));
        }
        place
    }

    fn sender_name(&self, message: &Value, sender: &str) -> gtk::Widget {
        let actor = str_of(message, "sender_id");
        if !chats::can_write_to(&self.service(), &actor) {
            return label(sender, &["caption-heading", "dim-label"]).upcast();
        }
        let name = gtk::Button::builder()
            .label(sender)
            .halign(gtk::Align::Start)
            .css_classes(["flat", "caption-heading", "chat-sender"])
            .build();
        let person = json!({
            "account_id": self.key.0, "actor": actor, "name": sender,
            "avatar": message["sender_avatar"],
        });
        let w = self.window().map(|w| Rc::downgrade(&w));
        name.connect_clicked(move |_| {
            if let Some(w) = w.as_ref().and_then(|w| w.upgrade()) {
                w.show_person(&person);
            }
        });
        name.upcast()
    }

    /// What a message holds, in its bubble.
    fn card(self: &Rc<Self>, message: &Value, sender: &str) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
        card.add_css_class("bubble");
        card.add_css_class("chat-bubble");
        card.set_focusable(true);
        let says = format!("{sender}, {}", time_of(message));
        card.update_property(&[gtk::accessible::Property::Label(&says)]);
        let (id, service) = (id_of(message), self.service());
        let aside = |text: &str| {
            let aside = label(text, &["caption", "dim-label", "chat-aside"]);
            aside.set_wrap(true);
            aside.set_ellipsize(gtk::pango::EllipsizeMode::None);
            aside
        };
        if message["forwarded"] == true {
            card.append(&aside(&match str_of(message, "forwarded_from") {
                from if from.is_empty() => t("chats.forwarded").to_string(),
                from => tf("chats.forwardedFrom", &[("name", &from)]),
            }));
        }
        if message["reply_to"].is_object() {
            card.append(&self.quoted(&message["reply_to"]));
        }
        let media = message["media"].as_array().cloned().unwrap_or_default();
        for (index, one) in media.iter().enumerate() {
            card.append(&media_view(self, id, index, one));
        }
        let unsupported = str_of(message, "unsupported");
        if !unsupported.is_empty() {
            let service = chats::service_name(&service);
            let says = tf("chats.unsupported", &[("service", &service)]);
            card.append(&aside(&match kind_text(&unsupported) {
                "" => says,
                kind => format!("{kind}. {says}"),
            }));
        }
        if message["state"] == "undecryptable" {
            card.append(&aside(t("chats.undecryptable")));
        }
        let runs = message["runs"].as_array().cloned().unwrap_or_default();
        if !runs.is_empty() {
            let (opening, asking) = (self.window(), self.window());
            let opening = opening.map(|w| Rc::downgrade(&w));
            let asking = asking.map(|w| Rc::downgrade(&w));
            let account = self.key.0.clone();
            let lifted = self.uncovered_text.borrow().get(&id) == Some(&runs);
            let (this, lifting) = (Rc::downgrade(self), runs.clone());
            card.append(&text_view(
                &runs,
                service == "telegram",
                lifted,
                move || {
                    if let Some(this) = this.upgrade() {
                        this.uncovered_text.borrow_mut().insert(id, lifting.clone());
                    }
                },
                move |url| {
                    if let Some(w) = opening.as_ref().and_then(|w| w.upgrade()) {
                        super::open_uri(&w.window, url);
                    }
                },
                move |actor, name| {
                    let name = name.trim_start_matches('@');
                    let person = json!({ "account_id": account, "actor": actor, "name": name });
                    if let Some(w) = asking.as_ref().and_then(|w| w.upgrade()) {
                        w.show_person(&person);
                    }
                },
            ));
        }
        if let Some(preview) = self.link_card(id, media.len(), &message["preview"]) {
            card.append(&preview);
        }

        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        foot.set_halign(gtk::Align::End);
        if message["edited"] == true {
            foot.append(&label("edited", &["caption", "dim-label"]));
        }
        foot.append(&label(&time_of(message), &["caption", "dim-label"]));
        if let Some((icon, says)) = state_mark(message) {
            let mark = gtk::Image::from_icon_name(icon);
            mark.set_pixel_size(12);
            mark.set_tooltip_text(Some(says));
            mark.add_css_class(if message["seen"] == true {
                "accent"
            } else {
                "dim-label"
            });
            foot.append(&mark);
        }
        card.append(&foot);

        // Ahead of the text, which has a menu of its own.
        let click = gtk::GestureClick::builder()
            .button(3)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let (this, about) = (Rc::downgrade(self), message.clone());
        click.connect_pressed(move |click, _, x, y| {
            let (Some(this), Some(card)) = (this.upgrade(), click.widget()) else {
                return;
            };
            click.set_state(gtk::EventSequenceState::Claimed);
            let link = card
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .and_downcast::<gtk::Label>()
                .and_then(|text| {
                    let at = gtk::graphene::Point::new(x as f32, y as f32);
                    let at = card.compute_point(&text, &at)?;
                    crate::mail_actions::link_at(&text, (at.x(), at.y()))
                });
            this.message_menu(&card, (x, y), &about, link.as_deref());
        });
        card.add_controller(click);
        let press = gtk::GestureLongPress::builder().touch_only(true).build();
        let (this, about) = (Rc::downgrade(self), message.clone());
        press.connect_pressed(move |press, x, y| {
            if let (Some(this), Some(card)) = (this.upgrade(), press.widget()) {
                press.set_state(gtk::EventSequenceState::Claimed);
                this.message_menu(&card, (x, y), &about, None);
            }
        });
        card.add_controller(press);
        let keys = gtk::EventControllerKey::new();
        let (this, about) = (Rc::downgrade(self), message.clone());
        keys.connect_key_pressed(move |keys, key, _, held| {
            let asks = key == gdk::Key::Menu
                || (key == gdk::Key::F10 && held.contains(gdk::ModifierType::SHIFT_MASK));
            match (this.upgrade(), keys.widget()) {
                (Some(this), Some(card)) if asks => {
                    let at = (0.0, f64::from(card.height()));
                    this.message_menu(&card, at, &about, None);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        card.add_controller(keys);
        card
    }

    /// The message this one answers, a press away.
    fn quoted(self: &Rc<Self>, quote: &Value) -> gtk::Button {
        let id = quote["message_id"].as_i64().unwrap_or_default();
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if id == 0 {
            words.append(&label(t("chats.goneQuote"), &["caption", "dim-label"]));
        } else {
            words.append(&label(&sender_of(quote), &["caption-heading"]));
            let text = label(&quote_text(quote), &["caption", "dim-label"]);
            text.set_max_width_chars(48);
            words.append(&text);
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if let Some(picture) = quoted_picture(self, id, &quote["media"]) {
            line.append(&picture);
        }
        line.append(&words);
        let button = gtk::Button::builder()
            .child(&line)
            .sensitive(id != 0)
            .css_classes(["flat", "chat-quoted"])
            .build();
        let this = Rc::downgrade(self);
        let chat = quote["chat_id"].as_i64().unwrap_or(self.key.1);
        button.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            if chat == this.key.1 {
                this.go_to(id);
            } else if let Some(w) = this.window() {
                w.open_chat(&(this.key.0.clone(), chat), id);
            }
        });
        button
    }

    /// What a link in a message leads to.
    fn link_card(self: &Rc<Self>, id: i64, index: usize, preview: &Value) -> Option<gtk::Box> {
        let url = str_of(preview, "url");
        if !is_safe_link(&url) {
            return None;
        }
        let parsed = glib::Uri::parse(&url, glib::UriFlags::NONE).ok();
        let host = parsed.and_then(|url| url.host()).unwrap_or_default();
        let site = str_of(preview, "site");
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        // What the site is called can be the sender's word, so where it is
        // comes first.
        let place = if site.is_empty() || site.eq_ignore_ascii_case(&host) {
            host.to_string()
        } else {
            format!("{host} · {site}")
        };
        words.append(&label(&place, &["caption-heading", "accent"]));
        for (key, class, lines) in [("title", "heading", 2), ("description", "caption", 3)] {
            let text = str_of(preview, key);
            if text.is_empty() {
                continue;
            }
            let text = label(&text, &[class]);
            text.set_wrap(true);
            text.set_lines(lines);
            text.set_max_width_chars(44);
            words.append(&text);
        }
        let button = gtk::Button::builder()
            .child(&words)
            .tooltip_text(&url)
            .css_classes(["flat", "chat-quoted"])
            .build();
        let w = self.window().map(|w| Rc::downgrade(&w));
        button.connect_clicked(move |_| {
            if let Some(w) = w.as_ref().and_then(|w| w.upgrade()) {
                super::open_uri(&w.window, &url);
            }
        });
        let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
        card.append(&button);
        let picture = &preview["picture"];
        if super::chat_media::is_picture(picture) {
            card.append(&media_view(self, id, index, picture));
        }
        Some(card)
    }

    fn reactions(self: &Rc<Self>, message: &Value) -> Option<adw::WrapBox> {
        let reactions = message["reactions"].as_array()?;
        if reactions.is_empty() {
            return None;
        }
        let line = adw::WrapBox::builder()
            .child_spacing(4)
            .line_spacing(4)
            .build();
        for reaction in reactions {
            let (key, mine) = (str_of(reaction, "key"), reaction["mine"] == true);
            let count = reaction["count"].as_u64().unwrap_or_default();
            let text = if count > 1 {
                format!("{key} {count}")
            } else {
                key.clone()
            };
            let button = gtk::Button::builder()
                .label(text)
                .sensitive(self.can("can_react"))
                .css_classes(["flat", "chat-reaction"])
                .build();
            if mine {
                button.add_css_class("mine");
            }
            let (this, id) = (Rc::downgrade(self), id_of(message));
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.react(id, &key, !mine);
                }
            });
            line.append(&button);
        }
        Some(line)
    }

    fn react(&self, message: i64, key: &str, added: bool) {
        self.command(
            "chat.react",
            json!({ "message_id": message, "key": key, "added": added }),
        );
    }

    /// One that wasn't sent, or may not have been.
    fn stuck(self: &Rc<Self>, message: &Value) -> gtk::Box {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let mut says = if message["state"] == "failed" {
            t("chats.failed").to_string()
        } else {
            t("chats.uncertain").to_string()
        };
        let error = str_of(message, "error");
        if !error.is_empty() {
            says = format!("{says}: {error}");
        }
        let says = label(&says, &["caption", "error"]);
        says.set_wrap(true);
        says.set_ellipsize(gtk::pango::EllipsizeMode::None);
        line.append(&says);
        let choices: &[(&str, &'static str)] = if self.is_paused() {
            &[(t("chats.discard"), "chat.discard")]
        } else {
            &[
                (t("updates.retry"), "chat.resend"),
                (t("chats.discard"), "chat.discard"),
            ]
        };
        for (name, command) in choices.iter().copied() {
            let button = gtk::Button::builder()
                .label(name)
                .css_classes(["flat", "caption-heading", "chat-thread"])
                .build();
            let (this, id) = (Rc::downgrade(self), id_of(message));
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.command(command, json!({ "message_id": id }));
                }
            });
            line.append(&button);
        }
        line
    }

    /// Do something in this chat's account.
    fn command(&self, command: &'static str, mut params: Value) {
        let Some(w) = self.window() else { return };
        params["account_id"] = json!(self.key.0);
        glib::spawn_future_local(async move {
            w.chat_command(command, params).await;
        });
    }

    fn message_menu(
        self: &Rc<Self>,
        card: &gtk::Widget,
        at: (f64, f64),
        message: &Value,
        link: Option<&str>,
    ) {
        let Some(w) = self.window() else { return };
        let mut choices: Vec<ask::Choice> = Vec::new();
        if let Some(link) = link.filter(|link| is_safe_link(link)) {
            let (weak, url) = (Rc::downgrade(&w), link.to_string());
            choices.push((
                "web-browser-symbolic",
                t("chat.actions.openLink"),
                Rc::new(move || {
                    if let Some(w) = weak.upgrade() {
                        super::open_uri(&w.window, &url);
                    }
                }),
            ));
            let (url, clipboard) = (link.to_string(), card.clipboard());
            choices.push((
                "meron-link-symbolic",
                t("chat.actions.copyLinkAddress"),
                Rc::new(move || clipboard.set_text(&url)),
            ));
        }
        let in_thread = !self.thread.is_empty();
        for act in acts(|what| self.can(what), self.is_paused(), in_thread, message) {
            let (this, message) = (Rc::downgrade(self), message.clone());
            choices.push((
                act.icon(),
                act.name(),
                Rc::new(move || {
                    if let Some(this) = this.upgrade() {
                        this.act(act, &message);
                    }
                }),
            ));
        }
        for (index, media) in message["media"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if str_of(media, "file").is_empty() && !self.can_download() {
                continue;
            }
            let (weak, media, id) = (Rc::downgrade(&w), media.clone(), id_of(message));
            let account = self.key.0.clone();
            choices.push((
                "document-save-symbolic",
                t("chats.saveFile"),
                Rc::new(move || {
                    if let Some(w) = weak.upgrade() {
                        w.save_chat_media(&account, id, index, &media);
                    }
                }),
            ));
        }
        let reacts = self.can("can_react") && message["state"] == "ok";
        if choices.is_empty() && !reacts {
            return;
        }
        let menu = ask::popover(choices);
        // feature: chat.reactions
        if reacts {
            menus::put_above(&menu, &self.reaction_choices(message, &menu));
        }
        w.popup_over(card, at, &menu);
    }

    fn reaction_choices(self: &Rc<Self>, message: &Value, menu: &gtk::Popover) -> gtk::Box {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let given = message["reactions"].as_array().cloned().unwrap_or_default();
        for emoji in crate::reactions::EMOJI {
            let mine = given
                .iter()
                .any(|one| one["key"] == emoji && one["mine"] == true);
            let button = gtk::Button::builder()
                .label(emoji)
                .css_classes(["flat", "chat-emoji"])
                .build();
            if mine {
                button.add_css_class("mine");
            }
            let (this, menu, id) = (Rc::downgrade(self), menu.downgrade(), id_of(message));
            button.connect_clicked(move |_| {
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                if let Some(this) = this.upgrade() {
                    this.react(id, emoji, !mine);
                }
            });
            line.append(&button);
        }
        line
    }

    fn act(self: &Rc<Self>, act: Act, message: &Value) {
        let Some(w) = self.window() else { return };
        let composer = self.composer.borrow().clone();
        match act {
            Act::Reply => {
                if let Some(composer) = composer {
                    composer.reply_to(message);
                }
            }
            // feature: chat.edit
            Act::Edit => {
                if let Some(composer) = composer {
                    composer.edit(message);
                }
            }
            Act::Thread => w.open_chat_thread(&self.key, &str_of(message, "thread")),
            Act::Forward => w.forward_chat(&self.key.0, message),
            Act::Copy => w.window.clipboard().set_text(&message_text(message)),
            Act::Discard => self.command("chat.discard", json!({ "message_id": id_of(message) })),
            Act::DeleteForMe | Act::DeleteForEveryone => {
                let everyone = act == Act::DeleteForEveryone;
                let (this, message) = (self.clone(), message.clone());
                glib::spawn_future_local(async move {
                    this.delete(&w, &message, everyone).await;
                });
            }
        }
    }

    // feature: chat.delete
    async fn delete(&self, w: &Rc<Window>, message: &Value, everyone: bool) {
        let kind = match str_of(&message["media"][0], "kind") {
            kind if kind.is_empty() => str_of(message, "unsupported"),
            kind => kind,
        };
        let text: String = masked_text(message).chars().take(ASKED).collect();
        let text = if text.trim().is_empty() {
            kind_text(&kind).to_string()
        } else {
            text
        };
        let action = if everyone {
            t("chats.deleteForEveryone")
        } else {
            t("chats.deleteForMe")
        };
        if ask::confirm(&w.front(), t("chats.confirmDelete"), &text, action, true).await {
            let params = json!({
                "account_id": self.key.0, "message_id": id_of(message), "for_everyone": everyone,
            });
            w.chat_command("chat.delete", params).await;
        }
    }
}

fn thread_line(message: &Value) -> Option<String> {
    let replies = message["replies"].as_u64().unwrap_or_default();
    if message["in_thread"] == true {
        Some(t("chats.inThread").to_string())
    } else if replies > 0 {
        Some(tf("chats.replies", &[("count", &replies)]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Value {
        json!({
            "id": 1, "state": "ok", "outgoing": true, "can_forward": true, "thread": "t",
            "runs": [{ "text": "Hi", "styles": [] }],
        })
    }

    #[test]
    fn a_quote_without_words_says_what_it_is() {
        let photo = |text: &str| json!({ "text": text, "kind": "photo" });
        assert_eq!(quote_text(&photo("")), kind_text("photo"));
        assert_eq!(quote_text(&photo("a\n tree")), "a tree");
        assert_eq!(quote_text(&json!({ "text": "" })), "");
    }

    #[test]
    fn what_a_message_offers_follows_what_the_chat_allows() {
        let everything = acts(|_| true, false, false, &message());
        assert_eq!(
            everything,
            [
                Act::Reply,
                Act::Thread,
                Act::Forward,
                Act::Copy,
                Act::Edit,
                Act::DeleteForMe,
                Act::DeleteForEveryone,
            ]
        );
        // Paused, or only to be read.
        assert_eq!(acts(|_| false, true, false, &message()), [Act::Copy]);
        assert!(!acts(|_| true, false, true, &message()).contains(&Act::Thread));
    }

    #[test]
    fn others_messages_are_not_edited_and_unsent_ones_only_discarded() {
        let mut theirs = message();
        theirs["outgoing"] = json!(false);
        let can = |what: &str| what != "can_delete_others";
        let offered = acts(can, false, false, &theirs);
        assert!(!offered.contains(&Act::Edit) && !offered.contains(&Act::DeleteForEveryone));
        let mut failed = message();
        failed["state"] = json!("failed");
        failed["can_forward"] = json!(false);
        assert_eq!(
            acts(|_| true, false, false, &failed),
            [Act::Copy, Act::Discard]
        );
    }

    #[test]
    fn what_the_service_no_longer_takes_is_not_offered() {
        let until = |ms: i64| {
            let mut own = message();
            own["edit_until"] = json!(glib::real_time() / 1000 + ms);
            own["delete_until"] = own["edit_until"].clone();
            acts(|_| true, false, false, &own)
        };
        let early = until(60_000);
        assert!(early.contains(&Act::Edit) && early.contains(&Act::DeleteForEveryone));
        let late = until(-1);
        assert!(!late.contains(&Act::Edit) && !late.contains(&Act::DeleteForEveryone));
        assert!(late.contains(&Act::DeleteForMe) && late.contains(&Act::Reply));
        // What an admin may do to others' messages has no such end.
        let mut theirs = message();
        theirs["outgoing"] = json!(false);
        theirs["delete_until"] = json!(1);
        assert!(acts(|_| true, false, false, &theirs).contains(&Act::DeleteForEveryone));
    }

    #[test]
    fn a_thread_says_how_long_it_is() {
        assert_eq!(thread_line(&json!({ "replies": 1 })).unwrap(), "1 reply");
        assert_eq!(thread_line(&json!({ "replies": 3 })).unwrap(), "3 replies");
        assert_eq!(thread_line(&json!({ "replies": 0 })), None);
        let within = json!({ "in_thread": true, "replies": 2 });
        assert_eq!(thread_line(&within).unwrap(), "In a thread");
    }
}
