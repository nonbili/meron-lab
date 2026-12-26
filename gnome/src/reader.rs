//! A mail conversation in the reading pane, as in Meron: the messages as chat
//! bubbles (the other side on the left, yours on the right), the actions Meron
//! keeps above a conversation, and a quick reply at the bottom.

use super::lock::{Lock, Route, Secrecy};
use super::stack::Stack;
use super::{READABLE_WIDTH, Target, Window, label, scrolled, str_of};
use crate::attachments::Attached;
use crate::attachments::Attachments;
use crate::compose::{Draft, Opening};
use crate::core::Core;
use crate::drafts::{Keeper, Writing, Written};
use crate::fold::{self, Bodies, FoldBox};
use crate::hotkeys;
use crate::thread_search::{self, ThreadSearch};
use adw::prelude::*;
use base64::Engine;
use chrono::{Local, NaiveDate, TimeZone};
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use webkit::prelude::*;

/// Where a mail's HTML is loaded from, so the `/media/<key>` addresses the
/// core gives its inline images point at the `meron-media` scheme, which
/// serves the attachment files.
pub const MAIL_BASE: &str = "meron-media://mail/";

/// How much of a conversation's top the floating actions cover: their
/// 12px gap above and their pill, as in Meron (see style.rs).
const TOOLBAR_COVER: i32 = 12 + 46;

thread_local! {
    /// Whether conversations show their details at the side.
    static DETAILS_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// A bubble drawn in a conversation, by its message's id.
pub type Drawn = (String, glib::WeakRef<gtk::Box>);

/// How a conversation's bubbles show their messages: the text the core reads
/// out of them, or each message's original formatting.
type ShowFormatted = Rc<dyn Fn(bool)>;

/// Draws the details panel again, when it is open.
type Redraw = Rc<dyn Fn()>;

/// Where a mail thread lives. Its id is "account#folder#t.<key>", the key in
/// URL-safe base64, as the desktop app's bridge reads it. A message without
/// a Message-ID is a thread of its own: "account#folder#<uid>", its key
/// "uid:<uid>".
#[derive(Clone)]
pub struct MailThread {
    pub account: String,
    pub folder: String,
    key: String,
}

impl MailThread {
    pub fn parse(thread_id: &str) -> Option<MailThread> {
        let first = thread_id.find('#')?;
        let last = thread_id.rfind('#')?;
        if last <= first {
            return None;
        }
        let end = &thread_id[last + 1..];
        let key = match end.strip_prefix("t.") {
            Some(encoded) => {
                let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded);
                String::from_utf8(key.ok()?).ok()?
            }
            None => format!("uid:{}", end.parse::<u32>().ok()?),
        };
        Some(MailThread {
            account: thread_id[..first].to_string(),
            folder: thread_id[first + 1..last].to_string(),
            key,
        })
    }

    pub fn thread_id(&self) -> String {
        let end = match self.key.strip_prefix("uid:") {
            Some(uid) => uid.to_string(),
            None => {
                let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&self.key);
                format!("t.{key}")
            }
        };
        format!("{}#{}#{end}", self.account, self.folder)
    }

    /// The same conversation in another folder of its account.
    pub fn in_folder(&self, folder: &str) -> MailThread {
        MailThread {
            folder: folder.to_string(),
            ..self.clone()
        }
    }

    /// The parameters every thread call takes.
    pub fn params(&self) -> Value {
        json!({ "account": self.account, "folder": self.folder, "thread_key": self.key })
    }
}

pub fn with(mut params: Value, extra: Value) -> Value {
    if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        params.extend(extra.clone());
    }
    params
}

impl Window {
    pub fn open_mail(self: Rc<Self>, mut thread: Value, target: Target, opened: u64) {
        let thread_id = str_of(&thread, "thread_id");
        let subject = str_of(&thread, "subject");
        let Some(ids) = MailThread::parse(&thread_id) else {
            let status = adw::StatusPage::builder()
                .icon_name("mail-read-symbolic")
                .title(&subject)
                .description("This kind of message can't be shown here yet.")
                .build();
            self.show(&thread_id, &status, &subject, "mail-read-symbolic", target);
            return;
        };
        glib::spawn_future_local(async move {
            let in_drafts = |thread: &Value| {
                str_of(thread, "folder_role") == "drafts" && ids.account != "local"
            };
            if in_drafts(&thread) {
                // One being saved right now is read once it is in.
                self.saves_settled().await;
            }
            let params = with(ids.params(), json!({ "thread_id": thread_id, "limit": 50 }));
            let messages = match self.core.call("messages.thread", params).await {
                Ok(result) => result["messages"].as_array().cloned().unwrap_or_default(),
                Err(err) => {
                    self.toasts.add_toast(adw::Toast::new(&err));
                    return;
                }
            };
            if !self.still_wanted(&thread_id, target, opened) {
                return;
            }
            fill_in(&mut thread, &ids.folder, &messages);
            // A draft of a new message opens in the editor, as in Meron; one
            // answering a conversation is shown in it, to edit from there.
            if in_drafts(&thread)
                && messages.iter().all(is_draft)
                && let Some(draft) = messages
                    .last()
                    .filter(|draft| str_of(draft, "references").trim().is_empty())
            {
                let wanted = || self.still_wanted(&thread_id, target, opened);
                let edited = self.edit_draft(&ids, draft, wanted).await;
                // Another may have been picked while its files were copied.
                let still = self.still_wanted(&thread_id, target, opened);
                if edited && self.open_thread_id.borrow().as_deref() == Some(&*thread_id) {
                    self.drop_pick();
                }
                if edited || !still {
                    return;
                }
            }
            let starred = thread["starred"].as_bool().unwrap_or(false);
            let place = Place::of(&thread, &ids);
            let view = self
                .clone()
                .conversation(&ids, &thread_id, &subject, &messages, starred, place);
            self.show(&thread_id, &view, &subject, "mail-read-symbolic", target);

            // Opening a conversation reads it, as in Gmail: at once, or once
            // it was looked at for as long as Preferences says.
            if thread["unread_count"].as_u64().unwrap_or(0) > 0
                && let Some(seconds) = self.prefs.read_after()
                && looked_at(view, seconds).await
            {
                let params = with(ids.params(), json!({ "seen": true }));
                if let Err(err) = self.core.call("messages.markRead", params).await {
                    self.toasts.add_toast(adw::Toast::new(&err));
                }
                self.reload_quiet();
            }
        });
    }

    /// The whole conversation, for a window of its own.
    pub fn conversation_page(
        self: &Rc<Self>,
        ids: &MailThread,
        subject: &str,
        messages: &[Value],
        starred: bool,
        place: Place,
    ) -> gtk::Box {
        self.clone()
            .conversation(ids, &ids.thread_id(), subject, messages, starred, place)
    }

    /// The whole conversation: its header, the bubbles, the quick reply.
    fn conversation(
        self: Rc<Self>,
        ids: &MailThread,
        thread_id: &str,
        subject: &str,
        messages: &[Value],
        starred: bool,
        place: Place,
    ) -> gtk::Box {
        let mut reply = Draft::reply(&ids.account, messages, subject);
        if self.prefs.quotes() {
            reply.quote = crate::compose::reply_quote(messages);
        }
        let mut forward = Draft::forward(&ids.account, messages, subject);
        let from = self
            .accounts
            .borrow()
            .iter()
            .find(|account| str_of(account, "id") == ids.account)
            .map(|account| crate::compose::answering_alias(account, messages))
            .unwrap_or_default();
        reply.from = from.clone();
        forward.from = from;
        let received = messages
            .iter()
            .find(|message| !message["outgoing"].as_bool().unwrap_or(false));
        // Whose picture the header shows.
        let address = match received {
            Some(message) => str_of(message, "from_addr"),
            None => crate::compose::split_addresses(&reply.to)
                .first()
                .map(|entry| crate::compose::bare_address(entry))
                .unwrap_or_default(),
        };
        let other = received.map(sender_name).unwrap_or_else(|| {
            reply
                .to
                .split('<')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string()
        });

        let bubbles = gtk::Box::new(gtk::Orientation::Vertical, 8);
        // The view the bubbles scroll in, and what their bodies share there:
        // where the conversation stays, and the floating "Show less" (see
        // fold).
        let column = gtk::Box::new(gtk::Orientation::Vertical, 14);
        // Room at the top for the actions floating there (see below).
        column.set_margin_top(TOOLBAR_COVER + 14);
        let room = readable(&column, "conversation");
        room.add_css_class("under-toolbar");
        let scroll = scrolled(&room);
        let (bodies, conversation) = Bodies::new(&scroll, true);
        let search = ThreadSearch::new(&bodies);
        // The bubbles drawn now, by message, for the details' way back.
        let rows: Rc<RefCell<Vec<Drawn>>> = Rc::default();
        // Grows by the replies sent from here, shown before the server has
        // the Sent copy.
        let messages = Rc::new(RefCell::new(messages.to_vec()));
        let shows_formatted = Rc::new(Cell::new(false));
        // Meron's other layout: each message as wide as the conversation, the
        // read ones but the newest closed to a line.
        let stack = self
            .prefs
            .stacks()
            .then(|| Rc::new(Stack::new(&messages.borrow())));
        let fill: ShowFormatted = {
            let stack = stack.clone();
            let (w, bubbles, messages) = (self.clone(), bubbles.clone(), messages.clone());
            let shows_formatted = shows_formatted.clone();
            let (bodies, search, rows) = (bodies.clone(), search.clone(), rows.clone());
            let (ids, thread_id) = (ids.clone(), thread_id.to_string());
            Rc::new(move |formatted| {
                shows_formatted.set(formatted);
                while let Some(child) = bubbles.first_child() {
                    bubbles.remove(&child);
                }
                search.clear();
                rows.borrow_mut().clear();
                if let Some(stack) = &stack {
                    stack.arrived(&messages.borrow());
                }
                let mut day: Option<NaiveDate> = None;
                for message in messages.borrow().iter() {
                    let date = message["date"].as_i64().unwrap_or(0);
                    let this_day = Local
                        .timestamp_opt(date, 0)
                        .single()
                        .map(|when| when.date_naive());
                    // Stacked, each message has its date.
                    if stack.is_none() && this_day != day {
                        if let Some(this_day) = this_day {
                            let separator = label(
                                &this_day.format("%A, %-d %B").to_string(),
                                &["caption-heading", "dim-label"],
                            );
                            separator.set_xalign(0.5);
                            separator.add_css_class("day-separator");
                            bubbles.append(&separator);
                        }
                        day = this_day;
                    }
                    let edit = (is_draft(message) && ids.account != "local").then(|| {
                        let (w, ids, thread_id) = (w.clone(), ids.clone(), thread_id.clone());
                        let id = str_of(message, "message_id");
                        move || w.clone().edit_shown_draft(&ids, &thread_id, &id)
                    });
                    let row = w.bubble(message, formatted, &bodies, &search, edit);
                    match &stack {
                        Some(stack) => bubbles.append(&stack.place(message, &row)),
                        None => bubbles.append(&row),
                    }
                    rows.borrow_mut()
                        .push((str_of(message, "id"), row.downgrade()));
                }
                // Searched again, in what is drawn now.
                search.run();
            })
        };
        let formatted_first = self.shows_formatting(&ids.account);
        fill(formatted_first);
        // Run as messages were added or changed: what else shows them.
        let changed: Rc<RefCell<Vec<Redraw>>> = Rc::default();
        // Read again as the core finds more of it, or more arrives; and as
        // the keys change, which whom a message can be trusted to be from
        // depends on.
        let watch: Rc<dyn Fn()> = {
            let (w, fill, messages) = (
                Rc::downgrade(&self),
                Rc::downgrade(&fill),
                Rc::downgrade(&messages),
            );
            let (bodies, rows) = (Rc::downgrade(&bodies), Rc::downgrade(&rows));
            let (changed, shows_formatted) = (Rc::downgrade(&changed), shows_formatted.clone());
            let arrivals = Rc::new(crate::refresh::Arrivals::new(
                w.clone(),
                ids,
                messages.clone(),
                bodies.clone(),
                rows.clone(),
            ));
            let params = with(ids.params(), json!({ "thread_id": thread_id, "limit": 50 }));
            // Changes come in bursts, and one read may overtake another.
            let (queued, asked) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0u64)));
            Rc::new(move || {
                if queued.replace(true) {
                    return;
                }
                let (w, fill, messages) = (w.clone(), fill.clone(), messages.clone());
                let (bodies, rows, changed) = (bodies.clone(), rows.clone(), changed.clone());
                let (params, shows_formatted) = (params.clone(), shows_formatted.clone());
                let (queued, asked) = (queued.clone(), asked.clone());
                let arrivals = arrivals.clone();
                glib::spawn_future_local(async move {
                    glib::timeout_future(std::time::Duration::from_millis(300)).await;
                    queued.set(false);
                    let Some(w) = w.upgrade() else { return };
                    let this = asked.get() + 1;
                    asked.set(this);
                    let Ok(read) = w.core.call("messages.thread", params).await else {
                        return;
                    };
                    let (Some(fill), Some(messages)) = (fill.upgrade(), messages.upgrade()) else {
                        return;
                    };
                    if asked.get() != this {
                        return;
                    }
                    let more = !str_of(&read, "next_cursor").is_empty();
                    let read = read["messages"].as_array().cloned().unwrap_or_default();
                    let (merged, differs) = crate::refresh::merge(&messages.borrow(), read, more);
                    let arrived = crate::refresh::arrived(&messages.borrow(), &merged);
                    messages.replace(merged);
                    arrivals.read_once_seen(arrived);
                    if !differs {
                        return;
                    }
                    let (Some(bodies), Some(rows)) = (bodies.upgrade(), rows.upgrade()) else {
                        return;
                    };
                    let place = bodies.place(&rows.borrow());
                    fill(shows_formatted.get());
                    if let Some((id, y)) = place
                        && let Some((_, row)) = rows.borrow().iter().find(|(of, _)| *of == id)
                        && let Some(row) = row.upgrade()
                    {
                        bodies.keep_place(&row, y);
                    }
                    if let Some(changed) = changed.upgrade() {
                        changed.borrow().iter().for_each(|redraw| redraw());
                    }
                });
            })
        };
        self.watch_keys(&watch);
        self.watch_mail(&ids.account, &watch);
        let kept = changed.clone();
        bubbles.connect_destroy(move |_| {
            let _ = (&watch, &kept);
        });
        // Only offered when a message has formatting of its own.
        let formatting = messages
            .borrow()
            .iter()
            .any(|message| !str_of(message, "body_html").is_empty())
            .then(|| fill.clone());
        let (header, actions, more) = self.clone().conversation_header(
            ids,
            thread_id,
            subject,
            &messages,
            starred,
            (&other, &address),
            &reply,
            &forward,
            place,
            formatting,
            stack,
            &changed,
        );
        column.append(&header);
        column.append(&bubbles);
        // Room at the end, as tall as the reply floating over it, so the
        // last message can scroll up clear of it.
        let end = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.append(&end);

        // The quick reply is as wide as the conversation above it.
        let sent = {
            let (fill, messages) = (fill.clone(), messages.clone());
            let (changed, bodies) = (changed.clone(), Rc::downgrade(&bodies));
            Rc::new(move |message: Value| {
                messages.borrow_mut().push(message);
                fill(shows_formatted.get());
                // Shown, wherever the conversation was scrolled to.
                if let Some(bodies) = bodies.upgrade() {
                    bodies.go_to_end();
                }
                changed.borrow().iter().for_each(|redraw| redraw());
            })
        };
        // As in Meron, Local Folders have no box: they send nothing
        // themselves, so an answer is written in the full editor.
        let reply = (ids.account != "local")
            .then(|| self.reply_box(&ids.account, subject, &other, &reply, &messages, sent))
            .map(|(place, action)| {
                conversation.insert_action_group("reply", Some(&action));
                place
            });
        // The box, or the buttons in its place. With neither, the box comes
        // when it is asked for by its key.
        let footer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let choice = self.prefs.footer();
        if let Some(reply) = &reply {
            footer.append(reply);
        }
        if choice == "actions" {
            let bar = action_bar(&actions, &more);
            footer.append(&bar);
            if let Some(reply) = &reply {
                reply.connect_visible_notify(move |reply| bar.set_visible(!reply.is_visible()));
            }
        }
        let width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        width.add_widget(&column);
        width.add_widget(&footer);

        // As in Meron, the conversation scrolls on under the controls
        // floating over it: the actions at the top, over a veil fading into
        // the messages, and the reply at the bottom, over the same veil
        // mirrored.
        let veil = gtk::Box::new(gtk::Orientation::Vertical, 0);
        veil.add_css_class("toolbar-veil");
        veil.set_valign(gtk::Align::Start);
        veil.set_can_target(false);
        conversation.add_overlay(&veil);
        actions.set_halign(gtk::Align::Start);
        more.set_halign(gtk::Align::End);
        // The details, in a panel at the side, as in Meron.
        let details = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text(format!("Conversation Details — {subject}"))
            .build();
        details.set_widget_name(hotkeys::DETAILS);
        details.add_css_class("flat");
        details.add_css_class("circular");
        more.prepend(&details);
        more.prepend(&thread_search::search_field(&search));
        for pill in [&actions, &more] {
            pill.add_css_class("toolbar-pill");
            pill.set_valign(gtk::Align::Start);
            conversation.add_overlay(pill);
        }
        // In a narrow pane, the search field, once open, would run into the
        // actions on the left: they step aside until there is room again.
        // Checked as the pills are placed, which changes nothing else.
        let (left, right) = (actions.downgrade(), more.downgrade());
        conversation.connect_get_child_position(move |overlay, widget| {
            let (Some(left), Some(right)) = (left.upgrade(), right.upgrade()) else {
                return None;
            };
            if widget == left.upcast_ref::<gtk::Widget>() {
                let width = |pill: &gtk::Box| pill.measure(gtk::Orientation::Horizontal, -1).1;
                let fits = width(&left) + width(&right) <= overlay.width();
                left.set_opacity(if fits { 1.0 } else { 0.0 });
                left.set_can_target(fits);
                left.set_can_focus(fits);
            }
            None
        });
        // Only the reply box itself takes the pointer: the conversation
        // showing through around it can still be clicked, and scrolled.
        let band = readable(&footer, "reply-band");
        band.pass_through();
        band.set_valign(gtk::Align::End);
        conversation.add_overlay(&band);
        // The wheel over the box scrolls the conversation, unless what is
        // written there scrolls itself.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let scrolls = scroll.downgrade();
        wheel.connect_scroll(move |wheel, _, dy| {
            let Some(scroll) = scrolls.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let adjustment = scroll.vadjustment();
            // As far as GTK's own scrolling goes for a wheel's click.
            let step = match wheel.unit() {
                gdk::ScrollUnit::Wheel => adjustment.page_size().powf(2.0 / 3.0),
                _ => 1.0,
            };
            adjustment.set_value(adjustment.value() + dy * step);
            glib::Propagation::Stop
        });
        footer.add_controller(wheel);
        let height = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
        height.add_widget(&end);
        height.add_widget(&band);
        // The box itself, not the veil around it, which still shows through.
        bodies.set_covers(TOOLBAR_COVER, &footer);

        let side = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(300)
            .build();
        side.add_css_class("details-side");
        // As wide as it asks for; the conversation takes the rest.
        side.set_hexpand(false);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideLeft)
            .hexpand(false)
            .child(&side)
            .build();
        let actions = {
            let (bodies, rows) = (Rc::downgrade(&bodies), rows.clone());
            let (saver, keeper, teller) = (self.clone(), self.clone(), self.clone());
            crate::details::Actions {
                show: Rc::new(move |id: &str| {
                    let row = rows
                        .borrow()
                        .iter()
                        .find(|(shown, _)| shown == id)
                        .and_then(|(_, row)| row.upgrade());
                    if let (Some(row), Some(bodies)) = (row, bodies.upgrade()) {
                        if !row.is_visible() {
                            // Closed to a line: opened, then shown.
                            row.set_visible(true);
                            let shown = row.clone();
                            return fold::after_layout(&row, move || {
                                bodies.show_at(shown.upcast_ref(), 0.0, 48.0);
                            });
                        }
                        bodies.show_at(row.upcast_ref(), 0.0, 48.0);
                    }
                }),
                save: Rc::new(move |key: &str, name: &str| saver.save_attachment(key, name)),
                file: Rc::new(move |key: &str| {
                    let (core, key) = (keeper.core.clone(), key.to_string());
                    Box::pin(async move { core.fetch_media(&key).await.ok() })
                }),
                tell: Rc::new(move |text: &str| teller.toasts.add_toast(adw::Toast::new(text))),
                contact: {
                    let w = self.clone();
                    Rc::new(move |address: &str| w.show_contact(address))
                },
                write: {
                    let w = self.clone();
                    Rc::new(move |name: &str, address: &str| {
                        w.compose(Draft::to(&crate::compose::named_address(name, address)));
                    })
                },
                messages_with: {
                    let w = self.clone();
                    Rc::new(move |address: &str| w.messages_with(address))
                },
            }
        };
        // One's own address, from the account the conversation is in.
        let own: Vec<String> = self
            .accounts
            .borrow()
            .iter()
            .filter(|account| str_of(account, "id") == ids.account)
            .map(|account| str_of(account, "email"))
            .collect();
        // Drawn as it opens, and as the messages change while it is open, from
        // the messages as they are then.
        let redraw: Redraw = {
            let (shown, open) = (side.downgrade(), details.downgrade());
            let subject_text = subject.to_string();
            Rc::new(move || {
                let (Some(shown), Some(open)) = (shown.upgrade(), open.upgrade()) else {
                    return;
                };
                if open.is_active() {
                    shown.set_child(Some(&crate::details::panel(
                        &subject_text,
                        &messages.borrow(),
                        &own,
                        &actions,
                    )));
                }
            })
        };
        changed.borrow_mut().push(redraw.clone());
        let sliding = revealer.clone();
        details.connect_toggled(move |details| {
            DETAILS_OPEN.set(details.is_active());
            redraw();
            sliding.set_reveal_child(details.is_active());
        });
        // Open as it was in the last conversation, as in Meron.
        revealer.set_transition_duration(0);
        details.set_active(DETAILS_OPEN.get());
        revealer.set_transition_duration(250);
        conversation.set_hexpand(true);
        let page = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        // The account's background, still behind the scrolling messages.
        match self.wallpaper(&ids.account) {
            Some(picture) => {
                let behind = gtk::Overlay::builder()
                    .child(&picture)
                    .hexpand(true)
                    .build();
                behind.add_overlay(&conversation);
                behind.set_measure_overlay(&conversation, true);
                page.append(&behind);
            }
            None => page.append(&conversation),
        }
        page.append(&revealer);
        page
    }

    /// The quick reply's place, and the action by which a message's menu has it
    /// answer that message rather than the conversation.
    fn reply_box(
        self: &Rc<Self>,
        account: &str,
        subject: &str,
        other: &str,
        reply: &Draft,
        messages: &Rc<RefCell<Vec<Value>>>,
        sent: Rc<dyn Fn(Value)>,
    ) -> (gtk::Box, gio::SimpleActionGroup) {
        let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let extras = crate::compose::reply_all_extras(messages.borrow().as_slice());
        let replying = {
            let (w, place) = (Rc::downgrade(self), place.downgrade());
            let (account, subject) = (account.to_string(), subject.to_string());
            let (other, reply) = (other.to_string(), reply.clone());
            Rc::new(ReplyBox {
                take: RefCell::default(),
                make: Box::new(move |this, chosen, begun| {
                    let (Some(w), Some(place)) = (w.upgrade(), place.upgrade()) else {
                        return;
                    };
                    let (mut draft, extras) = match chosen {
                        Some(message) => w.answer_to(&account, message, &subject),
                        None => (reply.clone(), extras.clone()),
                    };
                    // Locked for what it answered before, or by hand: it says
                    // so until the keys have been looked at again.
                    draft.secrecy.on |= begun.locked;
                    place.set_visible(
                        chosen.is_some()
                            || !begun.is_blank()
                            || !matches!(w.prefs.footer(), "actions" | "none"),
                    );
                    let card =
                        w.quick_reply(&other, &draft, extras, begun, chosen, this, sent.clone());
                    while let Some(old) = place.first_child() {
                        place.remove(&old);
                    }
                    place.append(&card);
                }),
            })
        };
        (replying.make)(&replying, None, Begun::default());

        let action = gio::SimpleAction::new("choose", Some(glib::VariantTy::STRING));
        let (messages, at) = (Rc::downgrade(messages), place.downgrade());
        action.connect_activate(move |_, id| {
            let id = id.and_then(|id| id.get::<String>()).unwrap_or_default();
            let chosen = messages.upgrade().and_then(|messages| {
                let messages = messages.borrow();
                let mut all = messages.iter();
                all.find(|one| str_of(one, "id") == id).cloned()
            });
            if let (Some(chosen), Some(place)) = (chosen, at.upgrade())
                && replying.answer(Some(&chosen))
                && let Some(text) = hotkeys::named(place.upcast_ref(), hotkeys::QUICK_REPLY)
            {
                // After the menu, which gives the focus back as it closes.
                glib::idle_add_local_once(move || {
                    text.grab_focus();
                });
            }
        });
        let group = gio::SimpleActionGroup::new();
        group.add_action(&action);
        (place, group)
    }

    /// A reply to one message of a conversation, quoting it whatever the
    /// setting says, and whom Reply All would add.
    fn answer_to(&self, account: &str, message: &Value, subject: &str) -> (Draft, Vec<String>) {
        let messages = std::slice::from_ref(message);
        let mut draft = Draft::reply(account, messages, subject);
        draft.quote = crate::compose::reply_quote(&[crate::compose::without_quoted_tail(message)]);
        draft.from = self
            .account(account)
            .map(|account| crate::compose::answering_alias(&account, messages))
            .unwrap_or_default();
        (draft, crate::compose::reply_all_extras(messages))
    }

    /// Subject, who takes part, and Meron's conversation actions: archive,
    /// delete, add to Tasks, star, and more.
    /// Returns the header to scroll with the conversation, and the actions to
    /// float over it: archive to star at the start, more at the end.
    #[allow(clippy::too_many_arguments)]
    fn conversation_header(
        self: Rc<Self>,
        ids: &MailThread,
        thread_id: &str,
        subject: &str,
        conversation: &Rc<RefCell<Vec<Value>>>,
        starred: bool,
        (other, address): (&str, &str),
        reply: &Draft,
        forward: &Draft,
        place: Place,
        formatting: Option<ShowFormatted>,
        stack: Option<Rc<Stack>>,
        changed: &RefCell<Vec<Redraw>>,
    ) -> (gtk::Box, gtk::Box, gtk::Box) {
        let messages = conversation.borrow();
        let messages = messages.as_slice();
        // The messages as they are by then, with replies sent from here.
        let as_shown = {
            let shown = Rc::downgrade(conversation);
            move || {
                let shown = shown.upgrade();
                shown.map(|all| all.borrow().clone()).unwrap_or_default()
            }
        };
        let title = gtk::Label::builder()
            .label(subject)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["title-3"])
            .build();
        let names = gtk::Box::new(gtk::Orientation::Vertical, 2);
        names.set_valign(gtk::Align::Center);
        names.set_hexpand(true);
        names.append(&title);
        let summary = label(&taking_part(messages), &["caption", "dim-label"]);
        names.append(&summary);
        let (summary, as_changed) = (summary.downgrade(), as_shown.clone());
        changed.borrow_mut().push(Rc::new(move || {
            if let Some(summary) = summary.upgrade() {
                summary.set_label(&taking_part(&as_changed()));
            }
        }));
        let tags = self.tag_line(&ids.account, crate::mail_actions::tags_on(messages));
        names.append(&tags.shown);

        // What can be done, each as a button: those pinned stand at the top,
        // the rest are in the menu.
        let mut tools: Vec<(&str, gtk::Button)> = Vec::new();
        if place.archivable {
            let archive = round_button("folder-symbolic", "Archive");
            archive.set_widget_name(hotkeys::ARCHIVE);
            let (w, params, of) = (self.clone(), ids.params(), ids.clone());
            archive.connect_clicked(move |button| {
                w.clone()
                    .remove_thread(&of, button, "messages.archive", params.clone(), "Archived")
            });
            tools.push(("archive", archive));
        }
        if place.spammable {
            let spam = round_button("mail-mark-junk-symbolic", "Mark as Spam");
            let (w, thread) = (
                self.clone(),
                json!({ "thread_id": thread_id, "account_id": ids.account }),
            );
            spam.connect_clicked(move |button| w.mark_spam(&thread, Some(button.clone().upcast())));
            tools.push(("spam", spam));
        }
        let delete = round_button(
            "user-trash-symbolic",
            if place.delete_is_final {
                "Delete Forever"
            } else {
                "Delete"
            },
        );
        delete.set_widget_name(hotkeys::DELETE);
        let (w, params, of) = (self.clone(), ids.params(), ids.clone());
        delete.connect_clicked(move |button| {
            // The window it is in, which may be one of its own.
            let over = button.clone();
            if !place.delete_is_final {
                w.clone().remove_thread(
                    &of,
                    button,
                    "messages.delete",
                    params.clone(),
                    "Moved to Trash",
                );
                return;
            }
            // As in Meron: what can't be undone is asked about first.
            let ask = adw::AlertDialog::new(
                Some("Delete Forever?"),
                Some("This conversation will be deleted for good. This can't be undone."),
            );
            ask.add_responses(&[("cancel", "_Cancel"), ("delete", "_Delete")]);
            ask.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            ask.set_close_response("cancel");
            let (asker, params, button, of) =
                (w.clone(), params.clone(), button.clone(), of.clone());
            ask.connect_response(None, move |_, response| {
                if response == "delete" {
                    asker.clone().remove_thread(
                        &of,
                        &button,
                        "messages.delete",
                        params.clone(),
                        "Deleted",
                    );
                }
            });
            ask.present(Some(&over));
        });
        tools.push(("delete", delete));

        // Adding to Tasks is real: the task links back to this conversation.
        let task = round_button("checkbox-checked-symbolic", "Add to Tasks");
        let w = self.clone();
        let (account, thread, title_text) = (
            ids.account.clone(),
            thread_id.to_string(),
            subject.to_string(),
        );
        // A second press while the first is still filing is dropped.
        let filing = Rc::new(Cell::new(false));
        task.connect_clicked(move |_| {
            if filing.replace(true) {
                return;
            }
            let (w, filing) = (w.clone(), filing.clone());
            let (title, account, thread) = (title_text.clone(), account.clone(), thread.clone());
            glib::spawn_future_local(async move {
                w.add_to_tasks(&title, &account, &thread).await;
                filing.set(false);
            });
        });
        if self.prefs.tasks() {
            tools.push(("tasks", task));
        }

        let star = gtk::ToggleButton::builder()
            .icon_name(if starred {
                "starred-symbolic"
            } else {
                "non-starred-symbolic"
            })
            .tooltip_text(if starred { "Unstar" } else { "Star" })
            .active(starred)
            .build();
        star.set_widget_name(hotkeys::STAR);
        star.add_css_class("flat");
        star.add_css_class("circular");
        if starred {
            star.add_css_class("star");
        }
        let w = self.clone();
        let star_ids = ids.clone();
        star.connect_toggled(move |star| {
            let on = star.is_active();
            star.set_icon_name(if on {
                "starred-symbolic"
            } else {
                "non-starred-symbolic"
            });
            star.set_tooltip_text(Some(if on { "Unstar" } else { "Star" }));
            if on {
                star.add_css_class("star");
            } else {
                star.remove_css_class("star");
            }
            let w = w.clone();
            let params = with(star_ids.params(), json!({ "starred": on }));
            glib::spawn_future_local(async move {
                if let Err(err) = w.core.call("messages.markStarred", params).await {
                    w.toasts.add_toast(adw::Toast::new(&err));
                }
                w.reload_quiet();
            });
        });
        tools.push(("star", star.upcast()));

        let print = round_button("document-print-symbolic", "Print…");
        let (w, all) = (self.clone(), as_shown.clone());
        print.connect_clicked(move |_| w.print_messages(&all()));
        tools.push(("print", print));
        let save = round_button("document-save-symbolic", "Save as File…");
        let (w, all) = (self.clone(), as_shown);
        save.connect_clicked(move |_| w.save_messages(&all()));
        if self.core.offers("messages.saveRaw") {
            tools.push(("saveEml", save));
        }
        let window = round_button("window-new-symbolic", "Open in New Window");
        let (w, of, name) = (self.clone(), ids.clone(), subject.to_string());
        window.connect_clicked(move |_| w.open_in_window(&of, &name, starred, place));
        tools.push(("openInNewWindow", window));
        // Local folders get no new mail to be told of.
        if ids.account != "local" && self.core.offers("mail.setMuted") {
            let muted = messages.iter().any(|message| message["muted"] == true);
            tools.push(("mute", self.mute_button(thread_id, muted)));
        }

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        actions.add_css_class(crate::palette::OFFERED);
        let pinned = self.prefs.toolbar();
        for id in &pinned {
            if let Some((_, button)) = tools.iter().find(|(of, _)| of == id) {
                actions.append(button);
            }
        }
        // Meron has this one in its menu alone; here it opens its own list.
        let mover = self.move_button(ids);
        let delete = tools.iter().find(|(id, _)| *id == "delete");
        actions.insert_child_after(
            &mover,
            delete
                .map(|(_, button)| button)
                .filter(|_| pinned.contains(&"delete"))
                .or(actions.last_child().and_downcast::<gtk::Button>().as_ref()),
        );
        tools.retain(|(id, _)| !pinned.contains(id));

        // More: replying in the full editor, and marking unread.
        let more_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        more_box.add_css_class(crate::palette::OFFERED);
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-horizontal-symbolic")
            .tooltip_text("More Actions")
            .popover(
                &gtk::Popover::builder()
                    .child(&more_box)
                    .has_arrow(false)
                    .build(),
            )
            .build();
        // What is in the menu must not hold it: a closed conversation would
        // stay in memory with it.
        let close = |menu: &glib::WeakRef<gtk::MenuButton>| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
        };
        more.add_css_class("flat");
        more.add_css_class("circular");
        let item = |icon: &str, text: &str| {
            let button = gtk::Button::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name(icon)
                        .label(text)
                        .halign(gtk::Align::Start)
                        .build(),
                )
                .build();
            button.add_css_class("flat");
            more_box.append(&button);
            button
        };
        let reply_button = item("mail-reply-sender-symbolic", "Reply");
        reply_button.set_widget_name(hotkeys::REPLY);
        let (w, draft) = (self.clone(), reply.clone());
        let menu = more.downgrade();
        reply_button.connect_clicked(move |_| {
            close(&menu);
            w.compose(draft.clone());
        });
        let extras = crate::compose::reply_all_extras(messages);
        if !extras.is_empty() {
            let all_button = item("mail-reply-all-symbolic", "Reply All");
            all_button.set_widget_name(hotkeys::REPLY_ALL);
            let draft = Draft {
                cc: crate::compose::cc_with(&reply.cc, &extras),
                ..reply.clone()
            };
            let (w, menu) = (self.clone(), more.downgrade());
            all_button.connect_clicked(move |_| {
                close(&menu);
                w.compose(draft.clone());
            });
        }
        let forward_button = item("mail-forward-symbolic", "Forward");
        forward_button.set_widget_name(hotkeys::FORWARD);
        let (w, draft) = (self.clone(), forward.clone());
        let menu = more.downgrade();
        forward_button.connect_clicked(move |_| {
            close(&menu);
            w.compose(draft.clone());
        });
        more_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        if let Some(show) = formatting {
            let toggle = gtk::ToggleButton::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("text-html-symbolic")
                        .label("Show Original Formatting")
                        .halign(gtk::Align::Start)
                        .build(),
                )
                .build();
            toggle.set_widget_name(hotkeys::FORMATTING);
            toggle.add_css_class("flat");
            // As the account's conversations open.
            toggle.set_active(self.shows_formatting(&ids.account));
            toggle.connect_toggled(move |toggle| show(toggle.is_active()));
            more_box.append(&toggle);
        }
        if let Some(stack) = stack {
            let all = item("view-list-symbolic", "Expand All");
            let menu = more.downgrade();
            let opening = stack.clone();
            all.connect_clicked(move |_| {
                close(&menu);
                opening.show_all(opening.any_closed());
            });
            more.popover().expect("popover set").connect_show(move |_| {
                all.set_visible(stack.is_several());
                if let Some(look) = all.child().and_downcast::<adw::ButtonContent>() {
                    look.set_label(if stack.any_closed() {
                        "Expand All"
                    } else {
                        "Collapse All"
                    });
                }
            });
        }
        // Only while the conversation is in the tab that follows the list.
        let keep = item("tab-new-symbolic", "Keep Open");
        let w = self.clone();
        let menu = more.downgrade();
        keep.connect_clicked(move |_| {
            close(&menu);
            w.keep_current();
        });
        let w = self.clone();
        let (shown, owner) = (keep.clone(), more.downgrade());
        more.popover().expect("popover set").connect_show(move |_| {
            if let Some(owner) = owner.upgrade() {
                shown.set_visible(w.in_current_tab(&owner));
            }
        });
        let unread = item("mail-unread-symbolic", "Mark as Unread");
        unread.set_widget_name(hotkeys::UNREAD);
        let w = self.clone();
        let unread_ids = ids.clone();
        let menu = more.downgrade();
        unread.connect_clicked(move |_| {
            close(&menu);
            let w = w.clone();
            let params = with(unread_ids.params(), json!({ "seen": false }));
            glib::spawn_future_local(async move {
                if let Err(err) = w.core.call("messages.markRead", params).await {
                    w.toasts.add_toast(adw::Toast::new(&err));
                }
                w.reload_quiet();
            });
        });
        more_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        // Each with its icon.
        let mut others: Vec<(&str, crate::ask::Choice)> = Vec::new();
        let (w, of) = (Rc::downgrade(&self), ids.clone());
        let run = Rc::new(move |run: &dyn Fn(&Rc<Window>, &MailThread)| {
            if let Some(w) = w.upgrade() {
                run(&w, &of);
            }
        });
        if ids.account != "local" {
            let (run, tags) = (run.clone(), tags.clone());
            others.push((
                "meron-tag-symbolic",
                (
                    "Tags…",
                    Rc::new(move || run(&|w, ids| w.edit_tags(ids, &tags))),
                ),
            ));
        }
        if self.prefs.tasks() {
            let (run, title) = (run.clone(), subject.to_string());
            let thread = thread_id.to_string();
            others.push((
                "alarm-symbolic",
                (
                    "Remind Me…",
                    Rc::new(move || run(&|w, ids| w.ask_to_remind(&title, &ids.account, &thread))),
                ),
            ));
        }
        for (icon, (text, run)) in others {
            let menu = more.downgrade();
            item(icon, text).connect_clicked(move |_| {
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                run();
            });
        }
        // What isn't pinned: its button stays out of sight among the pinned
        // ones, where its key finds it, and is pressed from here.
        for (_, own) in tools {
            own.set_visible(false);
            actions.append(&own);
            let (icon, text) = (
                own.icon_name().unwrap_or_default(),
                own.tooltip_text().unwrap_or_default(),
            );
            let entry = item(&icon, &text);
            let (menu, pressed) = (more.downgrade(), own.downgrade());
            entry.connect_clicked(move |_| {
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                if let Some(pressed) = pressed.upgrade() {
                    pressed.emit_clicked();
                }
            });
            // A star says what pressing it would do now.
            let entry = entry.downgrade();
            own.connect_tooltip_text_notify(move |own| {
                let look = entry.upgrade().and_then(|entry| entry.child());
                if let Some(look) = look.and_downcast::<adw::ButtonContent>() {
                    look.set_label(&own.tooltip_text().unwrap_or_default());
                    look.set_icon_name(&own.icon_name().unwrap_or_default());
                }
            });
        }
        let more_pill = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        more_pill.append(&more);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        header.add_css_class("conversation-head");
        let avatar = adw::Avatar::new(40, Some(other), true);
        self.picture(&avatar, address);
        avatar.set_valign(gtk::Align::Start);
        header.append(&avatar);
        header.append(&names);
        (header, actions, more_pill)
    }

    /// Mutes a conversation, or lets its new mail be told of again. Its
    /// tooltip says which, as it also names it in the menu.
    fn mute_button(self: &Rc<Self>, thread_id: &str, muted: bool) -> gtk::Button {
        let look = |button: &gtk::Button, muted: bool| {
            button.set_icon_name(if muted {
                "preferences-system-notifications-symbolic"
            } else {
                "notifications-disabled-symbolic"
            });
            button.set_tooltip_text(Some(if muted { "Unmute" } else { "Mute" }));
        };
        let button = round_button("notifications-disabled-symbolic", "Mute");
        look(&button, muted);
        let (w, id) = (Rc::downgrade(self), thread_id.to_string());
        let is_muted = Rc::new(Cell::new(muted));
        button.connect_clicked(move |button| {
            let Some(w) = w.upgrade() else { return };
            let (id, button, is_muted) = (id.clone(), button.downgrade(), is_muted.clone());
            glib::spawn_future_local(async move {
                let muted = !is_muted.get();
                let params = json!({ "thread_id": id, "muted": muted });
                if let Err(err) = w.core.call("mail.setMuted", params).await {
                    return w.say(&err);
                }
                is_muted.set(muted);
                if let Some(button) = button.upgrade() {
                    look(&button, muted);
                }
                w.reload_quiet();
            });
        });
        button
    }

    /// Meron's quick reply: write below the conversation and send, with the
    /// full editor a click away. `chosen` is the message it answers, if not the
    /// conversation, and `begun` what is written already.
    #[allow(clippy::too_many_arguments)]
    fn quick_reply(
        self: &Rc<Self>,
        other: &str,
        reply: &Draft,
        extras: Vec<String>,
        begun: Begun,
        chosen: Option<&Value>,
        place: &Rc<ReplyBox>,
        sent: Rc<dyn Fn(Value)>,
    ) -> gtk::Box {
        let text = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(9)
            .bottom_margin(9)
            .left_margin(4)
            .right_margin(4)
            .accepts_tab(false)
            .build();
        // A text view has no placeholder of its own. This one sits where the
        // first line, and the cursor, are.
        // It names whom the reply goes to: not always who began.
        let other = crate::compose::split_addresses(&reply.to)
            .first()
            .map(|entry| crate::compose::address_name(entry))
            .unwrap_or_else(|| other.to_string());
        let hint = label(&format!("Reply to {other}"), &["dim-label"]);
        hint.set_margin_start(4);
        hint.set_margin_top(9);
        hint.set_valign(gtk::Align::Start);
        hint.set_can_target(false);
        let overlay = gtk::Overlay::builder().child(&text).build();
        overlay.add_overlay(&hint);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(180)
            .hexpand(true)
            .child(&overlay)
            .build();

        // feature: compose.attachments
        let attachments = Attachments::new(begun.files);
        let attach = round_button("mail-attachment-symbolic", "Attach Files");
        let (picking, w) = (attachments.clone(), self.clone());
        attach.connect_clicked(move |_| picking.pick(&w.window, &w.toasts));
        attachments.accept_images(&text, self.core.profile.draft_files(""), &self.toasts);
        let full = round_button("view-fullscreen-symbolic", "Open Full Editor");
        full.set_widget_name(hotkeys::FULL_EDITOR);
        text.set_widget_name(hotkeys::QUICK_REPLY);
        let send = gtk::Button::from_icon_name("document-send-symbolic");
        send.set_tooltip_text(Some(if self.prefs.enter_sends() {
            "Send (Enter)"
        } else {
            "Send (Ctrl+Enter)"
        }));
        send.add_css_class("circular");
        send.add_css_class("suggested-action");
        send.set_sensitive(false);
        for button in [&attach, &full, &send] {
            button.set_valign(gtk::Align::Center);
        }
        // Whom Reply all would add, copied in from the recipients' line.
        let added: Rc<RefCell<Vec<String>>> = Rc::default();

        // The files sit in the reply's card, above what is written.
        let card = gtk::Box::new(gtk::Orientation::Vertical, 2);
        card.add_css_class("quick-reply");

        let buffer = text.buffer();
        // Something to send: words, or files alone. The card says so, for
        // whatever would close it.
        // The attachments, the text and the lock keep this, so it holds what
        // it looks at weakly: a closed conversation would stay in memory.
        let slot = Rc::new(RefCell::new(Keeper::new(&self.core)));
        let can_send = {
            let keeper = Rc::downgrade(&slot);
            let (buffer, attachments, ready, unsent) = (
                buffer.downgrade(),
                attachments.downgrade(),
                send.downgrade(),
                card.downgrade(),
            );
            move || {
                let (Some(buffer), Some(ready)) = (buffer.upgrade(), ready.upgrade()) else {
                    return;
                };
                let words = !buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .trim()
                    .is_empty();
                let (files, pending) =
                    attachments.upgrade().map_or((false, false), |attachments| {
                        (!attachments.is_empty(), attachments.is_pending())
                    });
                ready.set_sensitive((words || files) && !pending);
                if let Some(slot) = keeper.upgrade() {
                    let keeper = slot.borrow().clone();
                    keeper.changed();
                }
                if let Some(card) = unsent.upgrade() {
                    if words || files || pending {
                        card.add_css_class(UNSENT);
                    } else {
                        card.remove_css_class(UNSENT);
                    }
                }
            }
        };
        let shown = hint.clone();
        let on_text = can_send.clone();
        buffer.connect_changed(move |buffer| {
            shown.set_visible(buffer.char_count() == 0);
            on_text();
        });
        attachments.connect_changed(can_send.clone());

        // Encrypted when what it answers was, or everyone has a key.
        let lock = {
            let (reply, added) = (reply.clone(), added.clone());
            Lock::new(self, reply.secrecy.clone(), move || Route {
                account: reply.account.clone(),
                from: reply.from.clone(),
                to: vec![
                    reply.to.clone(),
                    crate::compose::cc_with(&reply.cc, &added.borrow()),
                    reply.bcc.clone(),
                ],
                in_reply_to: reply.in_reply_to.clone(),
            })
        };

        // The reply as it goes out, signed below what is written.
        let signature = self.signature_of(&reply.account);
        let written = {
            let (buffer, files) = (buffer.clone(), attachments.clone());
            let lock = lock.clone();
            let (reply, added) = (reply.clone(), added.clone());
            move || {
                let text = buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .to_string();
                let files = files.files();
                let blank = text.trim().is_empty() && files.is_empty();
                let draft = Draft {
                    body: if blank {
                        String::new()
                    } else {
                        crate::compose::with_quote(
                            &crate::signature::sign_reply(&text, &signature),
                            &reply.quote,
                        )
                    },
                    quote: String::new(),
                    attachments: files,
                    cc: crate::compose::cc_with(&reply.cc, &added.borrow()),
                    secrecy: if blank {
                        Secrecy::default()
                    } else {
                        lock.secrecy()
                    },
                    ..reply.clone()
                };
                Written { draft, blank }
            }
        };
        let new_keeper = {
            let (core, written) = (self.core.clone(), written.clone());
            Rc::new(move || {
                let keeper = Keeper::new(&core);
                // Said when the reply is left, not while it is written.
                keeper.follow(written.clone(), |_| {});
                keeper
            })
        };
        // Written already, it goes on in the draft it was kept in.
        *slot.borrow_mut() = match begun.keeper {
            Some(keeper) => {
                keeper.follow(written.clone(), |_| {});
                keeper
            }
            None => new_keeper(),
        };
        let changed = can_send.clone();
        lock.connect_changed(move |_| changed());
        let adding = attachments.downgrade();
        let looked_after = Writing {
            place: card.clone().upcast::<gtk::Widget>().downgrade(),
            keeper: slot.clone(),
            pending: Rc::new(move || adding.upgrade().is_some_and(|files| files.is_pending())),
        };
        self.look_after(looked_after.clone());

        let (recipients, plain_again) =
            recipients_line(reply, extras, added.clone(), full.clone(), &lock).unzip();

        // The next reply answers the conversation again.
        let done_with = chosen.is_some().then(|| place.clone());
        let moved_on = done_with.clone();

        // The draft moves to a tab of its own, as Meron's full editor does.
        let (w, draft) = (self.clone(), reply.clone());
        let (moving, moving_files) = (buffer.clone(), attachments.clone());
        let moving_added = added.clone();
        let moved_plain = plain_again.clone();
        let (moving_slot, starting) = (slot.clone(), new_keeper.clone());
        let moving_lock = lock.clone();
        full.connect_clicked(move |_| {
            let body = moving
                .text(&moving.start_iter(), &moving.end_iter(), false)
                .to_string();
            if moving_files.wait_for_pending(&w.toasts) {
                return;
            }
            // Taken out of the box only once the editor has them, with the
            // draft kept of them.
            let keeper = moving_slot.borrow().clone();
            w.come_forward();
            let opened = w.compose_from(
                Draft {
                    body,
                    attachments: moving_files.files(),
                    cc: crate::compose::cc_with(&draft.cc, &moving_added.borrow()),
                    secrecy: moving_lock.secrecy(),
                    ..draft.clone()
                },
                Opening {
                    keeper: Some(keeper),
                    ..Opening::default()
                },
            );
            if opened {
                // Emptying the box is no change to either draft: the next one
                // is followed from when it is empty.
                moving_slot.replace(Keeper::new(&w.core));
                moving.set_text("");
                moving_files.clear();
                // Whom it copied in went with it: the next reply starts plain.
                if let Some(plain_again) = &moved_plain {
                    plain_again();
                }
                moving_lock.restart(draft.secrecy.clone());
                let fresh = starting();
                moving_slot.replace(fresh);
                if let Some(place) = &moved_on {
                    place.answer(None);
                }
            }
        });

        // feature: compose.send
        let (w, draft) = (self.clone(), reply.clone());
        let (sending_slot, starting) = (slot.clone(), new_keeper.clone());
        let plain_again = plain_again.clone();
        // The button keeps this, which mustn't keep the button.
        let (sending, button) = (buffer.clone(), send.downgrade());
        let (writing, to_full) = (text.downgrade(), full.clone());
        let (files, attaching) = (attachments.clone(), attach.clone());
        // Whom it goes to opens the full editor, or changes the Cc: not while
        // the reply goes out.
        let addressing = recipients.clone();
        let sending_lock = lock.clone();
        let (reply_secrecy, quoted) = (reply.secrecy.clone(), reply.quote.clone());
        let busy = Rc::new(Cell::new(false));
        // What is written moves to the box made in place of this one.
        let take: Take = {
            let (w, busy, slot) = (Rc::downgrade(self), busy.clone(), slot.clone());
            let (buffer, files, lock) = (buffer.clone(), attachments.clone(), lock.clone());
            Box::new(move || {
                let w = w.upgrade()?;
                if busy.get() || files.wait_for_pending(&w.toasts) {
                    return None;
                }
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                let mut begun = Begun {
                    text: text.to_string(),
                    files: files.files(),
                    ..Begun::default()
                };
                let keeper = slot.replace(Keeper::new(&w.core));
                // One with a copy in Drafts has yet to take it out of there.
                if !begun.is_blank() || keeper.has_copy() {
                    begun.keeper = Some(keeper);
                } else {
                    keeper.close();
                }
                begun.locked = !begun.is_blank() && lock.secrecy().on;
                w.forget(std::slice::from_ref(&looked_after));
                Some(begun)
            })
        };
        place.take.replace(Some(take));
        let do_send = move |at: Option<i64>| {
            let (Some(button), Some(writing)) = (button.upgrade(), writing.upgrade()) else {
                return;
            };
            let body = sending
                .text(&sending.start_iter(), &sending.end_iter(), false)
                .to_string();
            // Files still being looked at come first, so a reply of only
            // a file says why it waits.
            if busy.get()
                || files.wait_for_pending(&w.toasts)
                || (body.trim().is_empty() && files.is_empty())
            {
                return;
            }
            // Nobody to answer, as in a thread of only one's own mail: the
            // full editor takes the reply, where someone can be added.
            if draft.to.trim().is_empty() {
                w.toasts
                    .add_toast(adw::Toast::new("Add someone to send it to"));
                to_full.emit_clicked();
                return;
            }
            // While it goes out, the reply can't be changed or moved.
            busy.set(true);
            button.set_sensitive(false);
            writing.set_sensitive(false);
            to_full.set_sensitive(false);
            attaching.set_sensitive(false);
            if let Some(addressing) = &addressing {
                addressing.set_sensitive(false);
            }
            files.set_locked(true);
            let mut draft = written().draft;
            let addressing = addressing.clone();
            let (lock, usual) = (sending_lock.clone(), reply_secrecy.clone());
            let quote = quoted.clone();
            let (w, sending, button, writing, to_full, attaching, files, busy, sent) = (
                w.clone(),
                sending.clone(),
                button,
                writing,
                to_full.clone(),
                attaching.clone(),
                files.clone(),
                busy.clone(),
                sent.clone(),
            );
            let plain_again = plain_again.clone();
            let done_with = done_with.clone();
            let (slot, starting) = (sending_slot.clone(), starting.clone());
            glib::spawn_future_local(async move {
                // A save under way comes first, and none crosses the send.
                let keeper = slot.borrow().clone();
                let ready = lock.ready().await;
                let turn = keeper.turn().await;
                // The files as they are now, read again: one may have
                // changed since it was attached.
                let checked = match ready {
                    Ok(secrecy) => {
                        draft.secrecy = secrecy;
                        files.checked().await
                    }
                    Err(err) => Err(err),
                };
                let (draft, result) = match checked {
                    Ok(checked) => {
                        let draft = Draft {
                            attachments: checked,
                            ..draft
                        };
                        let result = match at {
                            Some(at) => w
                                .schedule(draft.clone(), at)
                                .await
                                .map(|()| json!({}))
                                .map_err(|err| format!("Couldn't schedule it: {err}")),
                            None => w
                                .core
                                .call("send", draft.send_params())
                                .await
                                .map_err(|err| format!("Couldn't send: {err}")),
                        };
                        (draft, result)
                    }
                    // Nothing to say when the user thought better of it.
                    Err(err) if err.is_empty() => (draft, Err(err)),
                    Err(err) => (draft, Err(format!("Couldn't send: {err}"))),
                };
                busy.set(false);
                writing.set_sensitive(true);
                to_full.set_sensitive(true);
                attaching.set_sensitive(true);
                if let Some(addressing) = &addressing {
                    addressing.set_sensitive(true);
                }
                files.set_locked(false);
                match result {
                    Ok(result) => {
                        // What is written next is another reply.
                        let ending = {
                            let (w, keeper) = (w.clone(), keeper.clone());
                            keeper.close();
                            async move {
                                if let Err(err) = keeper.end(&turn).await {
                                    let done = if at.is_some() { "Scheduled" } else { "Sent" };
                                    w.say(&format!(
                                        "{done}, but its draft is still in Drafts: {err}"
                                    ));
                                }
                            }
                        };
                        sending.set_text("");
                        files.clear();
                        // The next reply starts as a plain one, as in Meron.
                        if let Some(plain_again) = &plain_again {
                            plain_again();
                        }
                        lock.restart(usual);
                        slot.replace(starting());
                        if let Some(place) = &done_with {
                            place.answer(None);
                        }
                        // Listed under Scheduled until it goes, not here.
                        if at.is_some() {
                            w.say("Message scheduled");
                            w.outbox_changed();
                            ending.await;
                            return w.reload_quiet();
                        }
                        // Shown as sent until the conversation reads the
                        // copy from the server.
                        let attachments: Vec<Value> = draft
                            .attachments
                            .iter()
                            .map(|file| json!({ "filename": file.name, "size": file.size, "sent": true }))
                            .collect();
                        let now = Local::now().timestamp();
                        // Folded in the conversation, as in the others.
                        let quote_start = draft
                            .body
                            .strip_suffix(&quote)
                            .filter(|_| !quote.is_empty())
                            .map(|own| own.encode_utf16().count());
                        sent(json!({
                            "id": fold::stand_in(&draft.body, now),
                            "outgoing": true,
                            "to": draft.to,
                            "body": draft.body,
                            "body_quote_start": quote_start,
                            "attachments": attachments,
                            "date": now,
                            "crypto": draft.secrecy.on.then(|| json!({
                                "encrypted": true,
                                "signed": true,
                                "trust": "verified",
                                "own": true,
                            })),
                        }));
                        w.warn_undelivered(&result);
                        ending.await;
                        w.reload_quiet();
                    }
                    Err(err) => {
                        // The reply stays in the box, to send again.
                        button.set_sensitive(true);
                        if !err.is_empty() {
                            w.say(&err);
                        }
                    }
                }
            });
        };
        let (on_click, on_time) = (do_send.clone(), do_send);
        send.connect_clicked(move |_| on_click(None));
        let later = crate::outbox::send_later_button(self, move |at| on_time(Some(at)));
        later.add_css_class("circular");
        later.set_valign(gtk::Align::Center);
        later.set_direction(gtk::ArrowType::Up);
        send.bind_property("sensitive", &later, "sensitive")
            .sync_create()
            .build();
        let w = Rc::downgrade(self);
        crate::forms::submit_on_enter(&card, &send, move || {
            w.upgrade().is_some_and(|w| w.prefs.enter_sends())
        });

        // As in Meron: the text has the box's whole width, and the buttons a
        // line of their own below it, with whom the reply goes to against
        // the send button.
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.append(&attach);
        bar.append(&later);
        bar.append(&full);
        let gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        gap.set_hexpand(true);
        bar.append(&gap);
        if let Some(recipients) = &recipients {
            bar.append(recipients);
        }
        for button in lock.buttons() {
            bar.append(button);
        }
        bar.append(&send);
        if let Some(message) = chosen {
            card.append(&chosen_strip(message, place));
        }
        card.append(attachments.widget());
        card.append(&scroll);
        card.append(lock.notes());
        card.append(&bar);
        attachments.accept_drops(&card, &self.toasts);
        // Now that all that follows it is there.
        buffer.set_text(&begun.text);
        can_send();
        card
    }
}

/// What is written in a quick reply, on its way to another box.
#[derive(Default)]
struct Begun {
    text: String,
    files: Vec<Attached>,
    /// Keeps its draft already.
    keeper: Option<Rc<Keeper>>,
    /// It was to go out encrypted.
    locked: bool,
}

impl Begun {
    fn is_blank(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }
}

/// Takes what is written out of a quick reply. None while it is on its way, or
/// waits for a file.
type Take = Box<dyn Fn() -> Option<Begun>>;

/// Puts a quick reply to a message, or to the conversation, in its place.
type MakeReply = Box<dyn Fn(&Rc<ReplyBox>, Option<&Value>, Begun)>;

/// Where a conversation's quick reply is written, made anew for each message
/// it is to answer.
struct ReplyBox {
    take: RefCell<Option<Take>>,
    make: MakeReply,
}

impl ReplyBox {
    /// Answer `chosen`, or the conversation, with what is written already.
    /// Whether that can be changed now.
    fn answer(self: &Rc<Self>, chosen: Option<&Value>) -> bool {
        let begun = self.take.borrow().as_ref().and_then(|take| take());
        let Some(begun) = begun else { return false };
        (self.make)(self, chosen, begun);
        true
    }
}

/// The message a quick reply answers, over its text: who wrote it, how it
/// begins, and a way back to answering the conversation.
fn chosen_strip(message: &Value, place: &Rc<ReplyBox>) -> gtk::Box {
    let line = if message["crypto"]["encrypted"] == true {
        "It was encrypted, so it isn’t quoted".to_string()
    } else {
        let body = str_of(&crate::compose::without_quoted_tail(message), "body");
        let start: String = body.chars().take(400).collect();
        match start.split_whitespace().collect::<Vec<_>>().join(" ") {
            blank if blank.is_empty() => str_of(message, "subject"),
            start => start,
        }
    };
    let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
    words.set_hexpand(true);
    words.append(&label(
        &sender_name(message),
        &["caption-heading", "accent"],
    ));
    words.append(&label(&line, &["caption", "dim-label"]));
    let cancel = round_button("window-close-symbolic", "Cancel");
    cancel.set_valign(gtk::Align::Center);
    let place = Rc::downgrade(place);
    cancel.connect_clicked(move |_| {
        if let Some(place) = place.upgrade() {
            place.answer(None);
        }
    });
    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    strip.add_css_class("reply-chosen");
    strip.append(&gtk::Image::from_icon_name("mail-reply-sender-symbolic"));
    strip.append(&words);
    strip.append(&cancel);
    strip
}

/// Wait until `view` was on screen, in a window in use, for `seconds` in a
/// row. False when it goes away before.
async fn looked_at(view: gtk::Box, seconds: u32) -> bool {
    let shown = view.downgrade();
    // Only what shows it keeps it from here.
    drop(view);
    let mut left = seconds;
    while left > 0 {
        glib::timeout_future_seconds(1).await;
        let Some(view) = shown.upgrade().filter(|view| view.root().is_some()) else {
            return false;
        };
        let in_use = view
            .root()
            .and_downcast::<gtk::Window>()
            .is_some_and(|window| window.is_active());
        left = if view.is_mapped() && in_use {
            left - 1
        } else {
            seconds
        };
    }
    true
}

/// Marks a quick reply with words or files in it.
const UNSENT: &str = "unsent";

/// Whether a quick reply in `widget` has something not yet sent.
pub fn has_unsent_reply(widget: &gtk::Widget) -> bool {
    if widget.has_css_class(UNSENT) {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if has_unsent_reply(&widget) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

/// Whether `widget` is in a quick reply with nothing in it yet, which Esc on
/// the board may close, as Meron does: there is nothing to lose.
pub fn in_empty_reply(widget: &gtk::Widget) -> bool {
    let mut at = Some(widget.clone());
    while let Some(widget) = at {
        if widget.has_css_class("quick-reply") {
            return !widget.has_css_class(UNSENT);
        }
        // A chat keeps what is written in it.
        if widget.has_css_class("chat-pane") {
            return true;
        }
        at = widget.parent();
    }
    false
}

impl Window {
    /// File a task that links back to a conversation. One with a task still
    /// open is only pointed out, as in Meron; one whose task is done can be
    /// added again, as a new follow-up.
    pub async fn add_to_tasks(&self, title: &str, account: &str, thread: &str) {
        let open = self
            .core
            .call("tasks.forThread", json!({ "thread_id": thread }))
            .await
            .is_ok_and(|result| {
                let tasks = result["tasks"].as_array();
                tasks.is_some_and(|tasks| tasks.iter().any(|task| task["done"] != true))
            });
        if open {
            return self.say("Already in Tasks");
        }
        let params = json!({ "title": title, "account": account, "thread_id": thread });
        match self.core.call("tasks.create", params).await {
            Ok(_) => self.say("Added to Tasks"),
            Err(err) => self.say(&err),
        }
    }

    /// Archive, move or delete the conversation `from` is in.
    pub fn remove_thread(
        self: Rc<Self>,
        ids: &MailThread,
        from: &impl IsA<gtk::Widget>,
        method: &'static str,
        params: Value,
        done: &str,
    ) {
        let (ids, from, done) = (
            ids.clone(),
            from.clone().upcast::<gtk::Widget>(),
            done.to_string(),
        );
        glib::spawn_future_local(async move {
            self.take_away(&ids, Some(&from), method, params, &done)
                .await;
        });
    }

    /// Open a draft in the editor, carrying on where it was left. Whether it
    /// could: one that can't be read whole would lose the rest as it is saved.
    /// It doesn't once it is no longer `wanted`.
    async fn edit_draft(
        self: &Rc<Self>,
        ids: &MailThread,
        draft: &Value,
        wanted_still: impl Fn() -> bool,
    ) -> bool {
        let id = str_of(draft, "message_id");
        if self.show_writing(&id) {
            return true;
        }
        let unread = matches!(
            draft["crypto"]["problem"].as_str(),
            Some("no_key" | "integrity" | "too_large" | "unreadable")
        );
        if draft["body_missing"].as_bool() == Some(true) || unread || id.trim().is_empty() {
            self.say("This draft couldn't be read, so it can't be edited here");
            return false;
        }
        let mut wanted = Vec::new();
        for file in draft["attachments"].as_array().into_iter().flatten() {
            let key = str_of(file, "key");
            let Ok(source) = self.core.fetch_media(&key).await else {
                self.say("A file of this draft isn't on this computer, so it can't be edited here");
                return false;
            };
            let root = self.core.profile.draft_files(&key);
            wanted.push((source, root, file.clone()));
        }
        // Copied: the core drops its own as each save replaces the draft.
        let copied = gio::spawn_blocking(move || {
            let mut copies = Vec::new();
            for (source, root, file) in wanted {
                match crate::files::copy_out(&source, &root, &str_of(&file, "filename")) {
                    Ok(path) => copies.push((path, file)),
                    Err(err) => return (copies, Some(err)),
                }
            }
            (copies, None)
        })
        .await;
        let keeper = Keeper::of(&self.core, &ids.account, &id);
        let (copies, failed) = copied.unwrap_or_else(|_| {
            let err = std::io::Error::other("something went wrong");
            (Vec::new(), Some(err))
        });
        keeper.owns_files(copies.iter().map(|(path, _)| path.clone()).collect());
        if !wanted_still() {
            return false;
        }
        if let Some(err) = failed {
            self.say(&format!(
                "A file of this draft couldn't be read, so it can't be edited here: {err}"
            ));
            return false;
        }
        // Opened by another click meanwhile.
        if self.show_writing(&id) {
            return true;
        }
        let attachments = copies
            .iter()
            .map(|(path, file)| Attached {
                path: path.to_string_lossy().into_owned(),
                name: str_of(file, "filename"),
                mime: str_of(file, "mime"),
                size: std::fs::metadata(path).map_or(0, |info| info.len()),
            })
            .collect();
        let html = str_of(draft, "body_html");
        let mut opened = crate::drafts::reopened(draft);
        let mut formatted = crate::drafts::has_formatting(&html);
        if formatted && let Some(lines) = crate::rich::from_html(&html) {
            // All of it can be edited here.
            formatted = false;
            opened.body = crate::rich::plain(&lines);
            opened.rich = Some(lines);
        }
        self.compose_from(
            Draft {
                account: ids.account.clone(),
                attachments,
                ..opened
            },
            Opening {
                keeper: Some(keeper),
                signed: true,
                formatted,
            },
        )
    }

    /// Edit a draft shown in its conversation, read again first: it may have
    /// changed, or gone, since it was drawn.
    fn edit_shown_draft(self: Rc<Self>, ids: &MailThread, thread_id: &str, id: &str) {
        self.come_forward();
        let (ids, id) = (ids.clone(), id.to_string());
        let params = with(ids.params(), json!({ "thread_id": thread_id, "limit": 50 }));
        glib::spawn_future_local(async move {
            if self.show_writing(&id) {
                return;
            }
            self.saves_settled().await;
            let read = match self.core.call("messages.thread", params).await {
                Ok(read) => read,
                Err(err) => {
                    self.say(&err);
                    return;
                }
            };
            let draft = read["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|message| is_draft(message) && str_of(message, "message_id") == id);
            match draft {
                Some(draft) => {
                    self.edit_draft(&ids, draft, || true).await;
                }
                None => self.say("This draft was sent or deleted"),
            }
        });
    }

    // feature: mail.save-attachment
    /// Save an attachment where the user picks, copied from the file the core
    /// keeps for it.
    pub fn save_attachment(self: &Rc<Self>, key: &str, filename: &str) {
        if self.core.media_file(key).is_none() {
            return self.say("This attachment isn't available");
        }
        let key = key.to_string();
        let dialog = gtk::FileDialog::builder()
            .initial_name(filename)
            .modal(true)
            .build();
        let w = self.clone();
        dialog.save(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |chosen| {
                // Nothing chosen: the dialog was canceled.
                let Ok(target) = chosen else { return };
                glib::spawn_future_local(async move {
                    let source = match w.core.fetch_media(&key).await {
                        Ok(source) => source,
                        Err(err) => return w.say(&err),
                    };
                    let (copy, _progress) = gio::File::for_path(&source).copy_future(
                        &target,
                        gio::FileCopyFlags::OVERWRITE,
                        glib::Priority::DEFAULT,
                    );
                    match copy.await {
                        Ok(()) => w.toasts.add_toast(adw::Toast::new("Attachment saved")),
                        Err(err) => w.toasts.add_toast(adw::Toast::new(err.message())),
                    }
                });
            },
        );
    }

    /// One message as a bubble: the other side's on the left with their
    /// avatar, yours on the right, drafts dashed. `formatted` shows its
    /// original formatting where it has any, else the text the core reads out
    /// of it.
    pub fn bubble(
        self: &Rc<Self>,
        message: &Value,
        formatted: bool,
        bodies: &Rc<Bodies>,
        search: &ThreadSearch,
        edit: Option<impl Fn() + 'static>,
    ) -> gtk::Box {
        let html = str_of(message, "body_html");
        let formatted = formatted && !html.is_empty();
        let id = str_of(message, "id");
        let outgoing = message["outgoing"].as_bool().unwrap_or(false);
        let date = message["date"].as_i64().unwrap_or(0);
        fold::adopt_sent_copy(&id, outgoing, &str_of(message, "body"), date);
        let (fold, body) = FoldBox::new(&id, bodies);
        let mut remote = None;
        if formatted {
            let shown = if self.shows_remote(message) {
                crate::remote::allowed(&html)
            } else {
                html.clone()
            };
            let web = self.mail_html_view(&shown, &fold);
            search.add_page(&web, &id, &fold);
            if crate::remote::is_blocked(&shown) {
                let page = web.downgrade();
                let html = crate::remote::allowed(&html);
                remote = Some(self.remote_button(message, move || {
                    if let Some(page) = page.upgrade() {
                        page.load_html(&html, Some(MAIL_BASE));
                    }
                }));
            }
        } else {
            plain_body(message, &fold, Some(search));
        }
        let card = bubble_card(message, &body, formatted, &self.message_menu(message));
        self.offer_quoting(message, body.upcast_ref());
        self.place_translation(message, &card, &body);
        if let Some(strip) = self.seal_strip(message) {
            card.insert_child_after(&strip, card.first_child().as_ref());
        }
        if let Some(seal) = self.seal(message)
            && let Some(head) = card.first_child().and_downcast::<gtk::Box>()
        {
            head.insert_child_after(&seal, head.first_child().as_ref());
        }
        if let Some(remote) = remote
            && let Some(head) = card.first_child().and_downcast::<gtk::Box>()
        {
            // Beside the message's menu, until it is used.
            let menu = head.last_child().and_then(|menu| menu.prev_sibling());
            head.insert_child_after(&remote, menu.as_ref());
        }
        let code = str_of(message, "verification_code");
        if !code.is_empty() {
            card.insert_child_after(&self.code_button(&code), card.first_child().as_ref());
        }
        if message["invite"].is_object() {
            card.insert_child_after(&self.invite_card(message), card.first_child().as_ref());
        }
        let files = self.attachment_list(message, &html);
        if let Some(files) = files {
            card.append(&files);
        }
        card.append(&self.reaction_line(message));
        if let Some(edit) = edit {
            let button = gtk::Button::builder()
                .label("Edit Draft")
                .halign(gtk::Align::End)
                .build();
            button.connect_clicked(move |_| edit());
            card.append(&button);
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if is_draft(message) {
            self.draft_bubbles
                .borrow_mut()
                .push((str_of(message, "message_id"), row.downgrade()));
        }
        let outgoing = message["outgoing"].as_bool().unwrap_or(false);
        row.set_halign(if formatted {
            gtk::Align::Fill
        } else if outgoing {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
        if !outgoing {
            let avatar = adw::Avatar::new(32, Some(&sender_name(message)), true);
            self.picture(&avatar, &str_of(message, "from_addr"));
            avatar.set_valign(gtk::Align::End);
            row.append(&avatar);
        }
        row.append(&card);
        row
    }

    /// The one-time code the core found in a sign-in mail: a click copies it.
    fn code_button(self: &Rc<Self>, code: &str) -> gtk::Button {
        let digits = label(code, &["heading", "monospace"]);
        digits.set_ellipsize(gtk::pango::EllipsizeMode::None);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.append(&gtk::Image::from_icon_name("dialog-password-symbolic"));
        line.append(&digits);
        line.append(&gtk::Image::from_icon_name("edit-copy-symbolic"));
        let button = gtk::Button::builder()
            .child(&line)
            .tooltip_text("Copy Code")
            .halign(gtk::Align::Start)
            .build();
        let (w, code) = (Rc::downgrade(self), code.to_string());
        button.connect_clicked(move |button| {
            button.clipboard().set_text(&code);
            if let Some(w) = w.upgrade() {
                w.say("Code copied");
            }
        });
        button
    }

    /// A message's files, each opened with a click, or saved. Images its formatting
    /// already shows inline aren't counted, as in Meron.
    fn attachment_list(self: &Rc<Self>, message: &Value, html: &str) -> Option<gtk::FlowBox> {
        let files: Vec<&Value> = message["attachments"]
            .as_array()?
            .iter()
            .filter(|file| {
                let key = str_of(file, "key");
                key.is_empty() || !html.contains(&format!("/media/{key}"))
            })
            .collect();
        if files.is_empty() {
            return None;
        }
        let list = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(3)
            .build();
        list.add_css_class("attachments");
        for file in files {
            let (key, name) = (str_of(file, "key"), str_of(file, "filename"));
            let name = if name.is_empty() {
                "Attachment".to_string()
            } else {
                name
            };
            let size = glib::format_size(file["size"].as_u64().unwrap_or(0));
            let opens = crate::files::openable(&name) && crate::files::openable(&key);
            let button = gtk::Button::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("mail-attachment-symbolic")
                        .label(format!("{name} · {size}"))
                        .build(),
                )
                .tooltip_text(if opens {
                    format!("Open {name}")
                } else {
                    format!("Save {name}…")
                })
                .build();
            if key.is_empty() {
                button.set_sensitive(false);
                button.set_tooltip_text(Some(if file["sent"].as_bool().unwrap_or(false) {
                    "Sent"
                } else if file["oversized"].as_bool().unwrap_or(false) {
                    "Too large to keep on this computer"
                } else {
                    "Not downloaded yet"
                }));
            }
            let (w, opening, named) = (self.clone(), key.clone(), name.clone());
            button.connect_clicked(move |_| w.open_attachment(&opening, &named));
            if !key.is_empty() {
                self.drag_attachment(&button, &key, &name);
            }
            if !opens {
                list.append(&button);
                continue;
            }
            let save = gtk::Button::from_icon_name("document-save-symbolic");
            save.set_tooltip_text(Some(&format!("Save {name}…")));
            let w = self.clone();
            save.connect_clicked(move |_| w.save_attachment(&key, &name));
            let pair = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            pair.add_css_class("linked");
            pair.append(&button);
            pair.append(&save);
            list.append(&pair);
        }
        Some(list)
    }

    /// A message's original formatting, as the core cleaned it: no scripts,
    /// and remote images only where the account allows them.
    fn mail_html_view(&self, html: &str, fold: &FoldBox) -> webkit::WebView {
        serve_media(&self.core);
        let web = webkit::WebView::new();
        if let Some(settings) = WebViewExt::settings(&web) {
            // The mail's own scripts never run; only the measuring and the
            // quote toggle below do.
            settings.set_enable_javascript_markup(false);
        }
        web.set_hexpand(true);
        web.set_size_request(-1, 120);
        web.set_zoom_level(self.prefs.message_scale());
        if let Some(content) = web.user_content_manager() {
            let font = crate::prefs::css_families(&crate::prefs::message_font());
            if !font.is_empty() {
                // The reader's own style: what the mail sets goes before it.
                content.add_style_sheet(&webkit::UserStyleSheet::new(
                    &format!("html, body {{ font-family: {font}; }}"),
                    webkit::UserContentInjectedFrames::TopFrame,
                    webkit::UserStyleLevel::User,
                    &[],
                    &[],
                ));
            }
            if self.prefs.fits_wide() {
                run_in_page(&content, FIT_WIDE_SCRIPT);
            }
            // After what fits its parts: measured as they are then.
            run_in_page(&content, WIDTH_SCRIPT);
            content.register_script_message_handler("meronWidth", None);
            let page = web.downgrade();
            content.connect_script_message_received(Some("meronWidth"), move |_, _| {
                if let Some(page) = page.upgrade() {
                    fit_page_height(&page);
                }
            });
        }
        if self.prefs.dark_bodies()
            && adw::StyleManager::default().is_dark()
            && let Some(content) = web.user_content_manager()
        {
            content.add_style_sheet(&webkit::UserStyleSheet::new(
                DARK_BODY_CSS,
                webkit::UserContentInjectedFrames::TopFrame,
                webkit::UserStyleLevel::User,
                &[],
                &[],
            ));
        }
        // A click (on a link, or the quote's toggle) leaves keyboard focus
        // where it is: focused, the view would scroll the conversation to the
        // top of a message taller than it.
        web.set_focus_on_click(false);
        if let Some(content) = web.user_content_manager() {
            fold_quote_in_page(&content, &web, fold);
            thread_search::searchable(&content);
        }
        // feature: mail.copy-image
        // WebKit's own menu copies and saves an image. What would open here,
        // where there is nowhere to open it, goes.
        web.connect_context_menu(|_, menu, _| {
            use webkit::ContextMenuAction as Action;
            for item in menu.items() {
                if matches!(
                    item.stock_action(),
                    Action::OpenImageInNewWindow
                        | Action::CopyImageUrlToClipboard
                        | Action::OpenLinkInNewWindow
                        | Action::OpenFrameInNewWindow
                        | Action::DownloadLinkToDisk
                        | Action::GoBack
                        | Action::GoForward
                        | Action::Stop
                        | Action::Reload
                ) {
                    menu.remove(&item);
                }
            }
            // Nothing left to offer: no empty menu.
            menu.n_items() == 0
        });
        web.load_html(html, Some(MAIL_BASE));
        crate::open_links_outside(&web);
        // A web view doesn't grow with its page, so it takes the page's height
        // once loaded.
        web.connect_load_changed(|web, event| {
            if event == webkit::LoadEvent::Finished {
                fit_page_height(web);
            }
        });
        let closing = web.downgrade();
        fold.set_content(&web, move || {
            if let Some(web) = closing.upgrade() {
                web.evaluate_javascript(
                    "window.meronCloseQuote && window.meronCloseQuote()",
                    None,
                    None,
                    None::<&gio::Cancellable>,
                    move |_| {},
                );
                fit_page_height(&web);
            }
        });
        web
    }
}

/// Serve the attachment files to the web views showing mail, at
/// meron-media://mail/media/<key>. Set up once, the first time it's needed.
pub fn serve_media(core: &Rc<Core>) {
    thread_local!(static SERVING: Cell<bool> = const { Cell::new(false) });
    if SERVING.replace(true) {
        return;
    }
    let Some(context) = webkit::WebContext::default() else {
        return;
    };
    let core = core.clone();
    context.register_uri_scheme("meron-media", move |request| {
        let path = request
            .path()
            .map(|path| path.to_string())
            .unwrap_or_default();
        let (core, request) = (core.clone(), request.clone());
        glib::spawn_future_local(async move {
            let file = match path.strip_prefix("/media/") {
                Some(key) => core.fetch_media(key).await.ok(),
                None => None,
            };
            match file.and_then(|file| std::fs::read(file).ok()) {
                Some(data) => {
                    let (kind, _) =
                        gio::content_type_guess(Some(path.as_str()), Some(data.as_slice()));
                    let mime = gio::content_type_get_mime_type(&kind);
                    let length = data.len() as i64;
                    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
                    request.finish(&stream, length, mime.as_deref());
                }
                None => {
                    let mut missing =
                        glib::Error::new(gio::IOErrorEnum::NotFound, "No such attachment");
                    request.finish_error(&mut missing);
                }
            }
        });
    });
}

/// What a list says of a conversation in `folder`, read from its messages
/// for one opened by its id alone, as from an event.
fn fill_in(thread: &mut Value, folder: &str, messages: &[Value]) {
    if thread["folder_role"].is_null()
        && let Some(here) = messages
            .iter()
            .find(|message| str_of(message, "folder_id") == folder)
    {
        thread["folder_role"] = here["folder_role"].clone();
    }
    if thread["starred"].is_null() {
        thread["starred"] = json!(messages.iter().any(|message| message["starred"] == true));
    }
    if thread["unread_count"].is_null() {
        let unread = messages.iter().filter(|message| message["unread"] == true);
        thread["unread_count"] = json!(unread.count());
    }
}

/// Where a conversation sits, which decides what archiving and deleting do.
#[derive(Clone, Copy)]
pub struct Place {
    /// Not for mail that's already archived, nor for local folders, which
    /// have no Archive.
    pub archivable: bool,
    /// In Trash, in Drafts, and in local folders, deleting is for good.
    pub delete_is_final: bool,
    /// Not for what is in Junk already, nor for what one writes.
    pub spammable: bool,
}

impl Place {
    /// Of a conversation in a list. None for feeds.
    pub fn in_list(thread: &Value) -> Option<Place> {
        let ids = MailThread::parse(&str_of(thread, "thread_id"))
            .filter(|_| !crate::is_feed_thread(thread))?;
        Some(Place::of(thread, &ids))
    }

    fn of(thread: &Value, ids: &MailThread) -> Place {
        let role = str_of(thread, "folder_role");
        let local = ids.account == "local";
        Place {
            archivable: !local && role != "archive",
            delete_is_final: local || role == "trash" || role == "drafts",
            spammable: !local && role != "junk" && role != "drafts",
        }
    }
}

/// The bubble's card: who wrote it and when, then the message, as text or in
/// `web` with its original formatting.
fn bubble_card(
    message: &Value,
    body: &gtk::Box,
    formatted: bool,
    menu: &gtk::MenuButton,
) -> gtk::Box {
    let outgoing = message["outgoing"].as_bool().unwrap_or(false);
    let draft = str_of(message, "folder_role") == "drafts";
    let name = sender_name(message);
    let date = message["date"].as_i64().unwrap_or(0);
    let time = Local
        .timestamp_opt(date, 0)
        .single()
        .map(|when| when.format("%H:%M").to_string())
        .unwrap_or_default();

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    if outgoing {
        let to = str_of(message, "to");
        let to = to
            .split('<')
            .next()
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .to_string();
        if !to.is_empty() {
            head.append(&label(&format!("To {to}"), &["caption", "dim-label"]));
        }
    } else {
        head.append(&label(&name, &["sender"]));
    }
    if draft {
        head.append(&label("Draft", &["caption-heading", "accent"]));
    }
    let when = label(&time, &["caption", "dim-label"]);
    when.set_hexpand(true);
    when.set_xalign(1.0);
    head.append(&when);
    head.append(menu);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
    card.add_css_class("bubble");
    card.add_css_class(if draft {
        "bubble-draft"
    } else if outgoing {
        "bubble-out"
    } else {
        "bubble-in"
    });
    card.append(&head);
    card.append(body);
    card.set_hexpand(formatted);
    card
}

/// Reply, reply all, forward and delete in a row under the conversation, for
/// who chose them instead of the box. Each is the conversation's own action,
/// in the pills at its top.
fn action_bar(actions: &gtk::Box, more: &gtk::Box) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.add_css_class("toolbar-pill");
    bar.set_halign(gtk::Align::Center);
    for (root, name, icon, text) in [
        (more, hotkeys::REPLY, "mail-reply-sender-symbolic", "Reply"),
        (
            more,
            hotkeys::REPLY_ALL,
            "mail-reply-all-symbolic",
            "Reply All",
        ),
        (more, hotkeys::FORWARD, "mail-forward-symbolic", "Forward"),
        (actions, hotkeys::DELETE, "user-trash-symbolic", "Delete"),
    ] {
        let Some(own) = hotkeys::named(root.upcast_ref(), name).and_downcast::<gtk::Button>()
        else {
            continue;
        };
        let button = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name(icon)
                    .label(text)
                    .build(),
            )
            .build();
        button.add_css_class("flat");
        if name == hotkeys::DELETE {
            button.add_css_class("error");
        }
        let own = own.downgrade();
        button.connect_clicked(move |_| {
            if let Some(own) = own.upgrade() {
                own.emit_clicked();
            }
        });
        bar.append(&button);
    }
    bar
}

/// Whether a message sits in Drafts.
pub fn is_draft(message: &Value) -> bool {
    message["folder_role"].as_str() == Some("drafts")
}

pub(crate) fn body_label(text: &str) -> gtk::Label {
    let size = gtk::pango::AttrList::new();
    size.insert(gtk::pango::AttrFloat::new_scale(
        crate::prefs::message_scale(),
    ));
    let font = crate::prefs::message_font();
    if !font.is_empty() {
        size.insert(gtk::pango::AttrString::new_family(&font));
    }
    gtk::Label::builder()
        .attributes(&size)
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(64)
        .selectable(true)
        .build()
}

/// A plain body, its quoted tail (where the core found one) folded behind a
/// "•••" toggle, as in Meron.
pub(crate) fn plain_body(message: &Value, fold: &FoldBox, search: Option<&ThreadSearch>) {
    let body = str_of(message, "body");
    let body = body.trim_end();
    let links = message["body_links"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let id = str_of(message, "id");
    // Its text, which the conversation's search, if any, marks.
    let text = |stretch: &str, from: usize, quote: Option<&gtk::ToggleButton>| {
        let label = body_label("");
        let pieces = thread_search::pieces(stretch, from, &links);
        match search {
            Some(search) => search.add(&label, pieces, &id, fold, quote),
            None => label.set_markup(&thread_search::markup(&pieces, &[])),
        }
        label
    };
    let quote_start = message["body_quote_start"].as_u64().map(|at| at as usize);
    let Some((reply, quote)) = quote_start.and_then(|at| split_at_utf16(body, at)) else {
        let shown = if body.is_empty() {
            body_label("(No text)")
        } else {
            text(body, 0, None)
        };
        fold.set_content(&shown, || {});
        return;
    };
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    column.append(&text(reply.trim_end(), 0, None));
    let toggle = gtk::ToggleButton::builder()
        .label("•••")
        .halign(gtk::Align::Start)
        .build();
    toggle.add_css_class("quote-toggle");
    let quote = text(quote, quote_start.unwrap_or_default(), Some(&toggle));
    let open = fold.fold().quote_is_open();
    quote.set_visible(open);
    toggle.set_active(open);
    toggle.set_tooltip_text(Some(if open {
        "Hide quoted text"
    } else {
        "Show quoted text"
    }));
    let weak = fold.downgrade();
    let shown = quote.clone();
    toggle.connect_toggled(move |toggle| {
        let Some(fold) = weak.upgrade() else { return };
        let open = toggle.is_active();
        toggle.set_tooltip_text(Some(if open {
            "Hide quoted text"
        } else {
            "Show quoted text"
        }));
        shown.set_visible(open);
        if open && !fold.fold().quote_is_open() {
            fold.quote_opened();
        } else if !open {
            fold.fold().close_quote();
            fold.refresh();
        }
    });
    column.append(&toggle);
    column.append(&quote);
    let closing = toggle.downgrade();
    fold.set_content(&column, move || {
        if let Some(toggle) = closing.upgrade() {
            toggle.set_active(false);
        }
    });
}

/// Whom the quick reply goes to, as in Meron: a plain reply keeps the Cc
/// and drops the other recipients, worth seeing before it goes out. The
/// line opens the full editor, where the addresses can be changed. When
/// Reply all would reach more people, it lists them instead, each to copy
/// in on this reply with a click, and the editor is one item further down:
/// Meron lists them on hover, which GNOME has no menus for. None when the
/// reply has nobody to go to.
fn recipients_line(
    reply: &Draft,
    extras: Vec<String>,
    added: Rc<RefCell<Vec<String>>>,
    full: gtk::Button,
    lock: &Rc<Lock>,
) -> Option<(gtk::Widget, Rc<dyn Fn()>)> {
    if reply.to.trim().is_empty() {
        return None;
    }
    let shown = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();
    let (to, cc) = (reply.to.clone(), reply.cc.clone());
    let show = {
        let (shown, added, lock) = (shown.clone(), added.clone(), lock.clone());
        move || {
            lock.rerouted();
            let cc = crate::compose::cc_with(&cc, &added.borrow());
            let mut markup = format!(
                "<b>To</b> {}",
                glib::markup_escape_text(&crate::compose::summarize_addresses(&to))
            );
            if !cc.is_empty() {
                markup.push_str(&format!(
                    "  <b>Cc</b> {}",
                    glib::markup_escape_text(&crate::compose::summarize_addresses(&cc))
                ));
            }
            shown.set_markup(&markup);
            // Everyone, spelled out.
            shown.set_tooltip_text(Some(&crate::compose::cc_with(&to, &[cc])));
        }
    };
    show();
    if extras.is_empty() {
        let button = gtk::Button::builder().child(&shown).build();
        button.add_css_class("flat");
        button.add_css_class("recipients");
        button.connect_clicked(move |_| {
            if full.is_sensitive() {
                full.emit_clicked();
            }
        });
        // Nobody to copy in, so nothing to forget.
        return Some((button.upcast(), Rc::new(|| {})));
    }
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let popover = gtk::Popover::builder()
        .child(&list)
        .has_arrow(false)
        .build();
    let button = gtk::MenuButton::builder()
        .child(&shown)
        .popover(&popover)
        .direction(gtk::ArrowType::Up)
        .tooltip_text("Recipients")
        .build();
    button.add_css_class("flat");
    button.add_css_class("recipients");
    let item = |child: &gtk::Widget| {
        let item = gtk::Button::builder().child(child).build();
        item.add_css_class("flat");
        list.append(&item);
        item
    };
    let mut copies = Vec::new();
    for entry in extras {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let cc = label("Cc", &["dim-label"]);
        cc.add_css_class("heading");
        row.append(&cc);
        row.append(&label(&crate::compose::address_name(&entry), &[]));
        let copy = item(row.upcast_ref());
        copy.set_tooltip_text(Some(&entry));
        let (added, show, menu) = (added.clone(), show.clone(), popover.downgrade());
        copy.connect_clicked(move |copy| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
            copy.set_visible(false);
            added.borrow_mut().push(entry.clone());
            show();
        });
        copies.push(copy);
    }
    list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let edit = item(
        adw::ButtonContent::builder()
            .icon_name("view-fullscreen-symbolic")
            .label("Edit Recipients…")
            .halign(gtk::Align::Start)
            .build()
            .upcast_ref(),
    );
    let menu = popover.downgrade();
    edit.connect_clicked(move |_| {
        if let Some(menu) = menu.upgrade() {
            menu.popdown();
        }
        if full.is_sensitive() {
            full.emit_clicked();
        }
    });
    // Forgets whom this reply copied in, offering them again.
    let plain_again: Rc<dyn Fn()> = Rc::new(move || {
        added.borrow_mut().clear();
        for copy in &copies {
            copy.set_visible(true);
        }
        show();
    });
    Some((button.upcast(), plain_again))
}

/// `text` cut at `at`, counted in UTF-16 units as the core gives quote
/// offsets; None where that is not inside it.
pub(crate) fn split_at_utf16(text: &str, at: usize) -> Option<(&str, &str)> {
    thread_search::byte_at_utf16(text, at)
        .filter(|&index| index > 0 && index < text.len())
        .map(|index| text.split_at(index))
}

/// How many messages a conversation has, and who wrote them.
fn taking_part(messages: &[Value]) -> String {
    let mut people: Vec<String> = Vec::new();
    for message in messages {
        // A reply just sent from here has no name yet.
        let name = sender_name(message);
        if !name.is_empty() && !people.contains(&name) {
            people.push(name);
        }
    }
    let count = match messages.len() {
        1 => "1 message".to_string(),
        n => format!("{n} messages"),
    };
    format!("{count} · {}", people.join(", "))
}

pub fn sender_name(message: &Value) -> String {
    let name = str_of(message, "from_name");
    if name.is_empty() {
        str_of(message, "from_addr")
    } else {
        name
    }
}

/// `child` at a readable width, kept on the left of a wide pane like the
/// feed cards (a clamp centers what it holds, so a spacer takes the rest).
/// A conversation's column: no wider than reads well, kept on the left.
pub fn readable(child: &impl IsA<gtk::Widget>, class: &str) -> crate::readable::Readable {
    let column = crate::readable::Readable::new(child, READABLE_WIDTH);
    column.add_css_class(class);
    column
}

fn round_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button.add_css_class("circular");
    button
}

/// Sizes a mail's web view to its page, which it doesn't grow with by itself.
/// It measures what the page shows rather than how far it scrolls, which is
/// never less than the view's own height: so the view shrinks again when the
/// quote closes.
fn fit_page_height(web: &webkit::WebView) {
    let sized = web.clone();
    web.evaluate_javascript(
        PAGE_HEIGHT_SCRIPT,
        None,
        None,
        None::<&gio::Cancellable>,
        move |height| {
            let height = height.map(|value| value.to_int32()).unwrap_or(480);
            let height = (f64::from(height) * sized.zoom_level()).ceil() as i32;
            sized.set_size_request(-1, height.clamp(40, 20_000));
        },
    );
}

fn run_in_page(content: &webkit::UserContentManager, script: &str) {
    content.add_script(&webkit::UserScript::new(
        script,
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserScriptInjectionTime::End,
        &[],
        &[],
    ));
}

/// Tells of a page's width as it changes, and with it how tall its text is:
/// the page may load before it has a place, and its pane may be resized.
const WIDTH_SCRIPT: &str = r#"(() => {
  let width = document.documentElement.clientWidth;
  window.addEventListener('resize', () => {
    const now = document.documentElement.clientWidth;
    if (now === width) return;
    width = now;
    window.webkit.messageHandlers.meronWidth.postMessage(true);
  });
})()"#;

/// Shrinks the parts of a mail too wide for its page until they fit, now and
/// as the page's width changes, as Meron does: the outermost part that sticks
/// out, so what already fits keeps its size.
const FIT_WIDE_SCRIPT: &str = r#"(() => {
  const fitted = new Map();
  const blocks = new Set(['block', 'table', 'flow-root', 'flex', 'grid']);
  const find = (parent, limit) => {
    // A flex or grid item is sized by what it is in: look inside it instead.
    const placed = /\b(?:flex|grid)\b/.test(getComputedStyle(parent).display);
    for (const child of parent.children) {
      if (fitted.has(child)) continue;
      const box = child.getBoundingClientRect();
      const sticksOut = box.right > limit + 1;
      if (!sticksOut && child.scrollWidth <= child.clientWidth + 1) continue;
      const style = getComputedStyle(child);
      if (!sticksOut && style.overflowX !== 'visible') continue;
      if (sticksOut && !placed && blocks.has(style.display) && style.float === 'none'
          && (style.position === 'static' || style.position === 'relative')) {
        const side = (name) => Math.max(0, parseFloat(style[name]) || 0);
        fitted.set(child, Math.max(child.scrollWidth, child.offsetWidth)
          + side('marginLeft') + side('marginRight'));
      } else {
        find(child, limit);
      }
    }
  };
  const fit = () => {
    const page = document.documentElement.clientWidth;
    if (!document.body || !page) return;
    find(document.body, page);
    for (const [part, natural] of fitted) {
      const parent = part.parentElement;
      if (!parent) continue;
      const style = getComputedStyle(parent);
      const room = Math.min(parent.clientWidth, page - parent.getBoundingClientRect().left)
        - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0);
      if (room > 0 && natural > 0) part.style.setProperty('zoom', String(Math.min(1, room / natural)));
    }
  };
  fit();
  window.addEventListener('load', fit);
  window.addEventListener('resize', fit);
})()"#;

const PAGE_HEIGHT_SCRIPT: &str = r#"(() => {
  const body = document.body;
  if (!body) return document.documentElement.scrollHeight;
  const shown = document.createRange();
  shown.selectNodeContents(body);
  const style = getComputedStyle(body);
  return Math.ceil(shown.getBoundingClientRect().bottom + window.scrollY
    + parseFloat(style.paddingBottom) + parseFloat(style.marginBottom));
})()"#;

/// Folds the quoted tail the core marked in a mail's page behind a "•••"
/// toggle, as in Meron, and tells `fold` when the reader opens it, or moves
/// keyboard focus below the fold.
fn fold_quote_in_page(content: &webkit::UserContentManager, web: &webkit::WebView, fold: &FoldBox) {
    let open = fold.fold().quote_is_open();
    content.add_style_sheet(&webkit::UserStyleSheet::new(
        QUOTE_FOLD_CSS,
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserStyleLevel::User,
        &[],
        &[],
    ));
    content.add_script(&webkit::UserScript::new(
        &QUOTE_FOLD_SCRIPT.replace("OPEN", if open { "true" } else { "false" }),
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserScriptInjectionTime::End,
        &[],
        &[],
    ));
    content.register_script_message_handler("meronQuote", None);
    content.register_script_message_handler("meronFocus", None);
    let (weak, page) = (fold.downgrade(), web.downgrade());
    content.connect_script_message_received(Some("meronQuote"), move |_, value| {
        let (Some(fold), Some(page)) = (weak.upgrade(), page.upgrade()) else {
            return;
        };
        if value.to_boolean() {
            fold.quote_opened();
        } else {
            fold.fold().close_quote();
            fold.refresh();
        }
        fit_page_height(&page);
    });
    let (weak, page) = (fold.downgrade(), web.downgrade());
    content.connect_script_message_received(Some("meronFocus"), move |_, value| {
        if let Some(fold) = weak.upgrade() {
            let zoom = page.upgrade().map_or(1.0, |page| page.zoom_level());
            fold.focused_at(value.to_double() * zoom);
        }
    });
}

/// Light mail turned dark, its pictures turned back to their own colors.
const DARK_BODY_CSS: &str = "
html { background: #fff; filter: invert(0.88) hue-rotate(180deg); }
img, video, picture, svg { filter: invert(1) hue-rotate(180deg); }
";

const QUOTE_FOLD_CSS: &str = "
.meron-quote-folded [data-meron-quote] { display: none !important; }
.meron-quote-toggle {
  display: block; margin: 6px 0; padding: 0; width: 28px; height: 14px;
  border-radius: 999px; border: 1px solid rgba(127, 127, 127, 0.5);
  background: rgba(127, 127, 127, 0.12); color: inherit; cursor: pointer;
  font: bold 10px/12px sans-serif;
}
.meron-quote-toggle::before { content: '\\2022\\2022\\2022'; letter-spacing: 1px; }
";

// The dots are drawn by the style sheet, so the page's text has none.
const QUOTE_FOLD_SCRIPT: &str = "
(function () {
  var root = document.documentElement;
  var first = document.querySelector('[data-meron-quote]');
  if (first && first.parentNode) {
    var toggle = document.createElement('button');
    toggle.type = 'button';
    toggle.className = 'meron-quote-toggle';
    first.parentNode.insertBefore(toggle, first);
    var apply = function (open) {
      root.classList.toggle('meron-quote-folded', !open);
      toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
      toggle.title = open ? 'Hide quoted text' : 'Show quoted text';
    };
    toggle.addEventListener('click', function (event) {
      event.preventDefault();
      var open = root.classList.contains('meron-quote-folded');
      apply(open);
      window.webkit.messageHandlers.meronQuote.postMessage(open);
    });
    window.meronCloseQuote = function () { apply(false); };
    apply(OPEN);
  }
  document.addEventListener('focusin', function (event) {
    var target = event.target;
    if (target && target.getBoundingClientRect) {
      window.webkit.messageHandlers.meronFocus.postMessage(target.getBoundingClientRect().bottom + window.scrollY);
    }
  });
})();
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_opened_by_its_id_is_where_its_folder_is() {
        let messages = [
            json!({ "folder_id": "INBOX", "folder_role": "inbox", "unread": false }),
            json!({ "folder_id": "Trash", "folder_role": "trash", "unread": true, "starred": true }),
        ];
        let mut thread = json!({ "thread_id": "a#Trash#7" });
        fill_in(&mut thread, "Trash", &messages);
        assert_eq!(thread["folder_role"], "trash");
        assert_eq!(thread["starred"], true);
        assert_eq!(thread["unread_count"], 1);
        // What a list said stands.
        let mut listed = json!({ "folder_role": "inbox", "starred": false, "unread_count": 0 });
        let same = listed.clone();
        fill_in(&mut listed, "Trash", &messages);
        assert_eq!(listed, same);
    }

    #[test]
    fn thread_ids_are_read_and_written_back() {
        for (id, folder, key) in [
            ("a@example.org#INBOX#t.dG9waWM", "INBOX", "topic"),
            ("a@example.org#C#Notes#t.dG9waWM", "C#Notes", "topic"),
            ("a@example.org#INBOX#42", "INBOX", "uid:42"),
        ] {
            let ids = MailThread::parse(id).unwrap();
            assert_eq!((ids.folder.as_str(), ids.key.as_str()), (folder, key));
            assert_eq!(ids.thread_id(), id);
        }
        for wrong in ["", "a#b", "a#b#x", "a#b#t.%"] {
            assert!(MailThread::parse(wrong).is_none());
        }
    }
}
