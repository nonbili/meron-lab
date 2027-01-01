//! A mail conversation in the reading pane, as in Meron: the messages as chat
//! bubbles (the other side on the left, yours on the right), between its head
//! (conversation_header.rs) and a quick reply (quick_reply.rs). HTML mail is
//! shown by mail_web.rs.

use super::i18n::{because, plain, t, tf};
use super::lock::Lock;
use super::mail_web::MAIL_BASE;
use super::marks::Mark;
use super::quick_reply::{Copies, looked_at};
use super::stack::Stack;
use super::{Target, Window, label, scrolled, str_of};
use crate::attachments::Attached;
use crate::attachments::{Drags, drop_area};
use crate::compose::{Draft, Opening};
use crate::drafts::Keeper;
use crate::floating;
use crate::fold::{self, Bodies, FoldBox};
use crate::hotkeys;
use crate::side::Side;
use crate::thread_search::{self, ThreadSearch};
use adw::prelude::*;
use base64::Engine;
use chrono::{Local, NaiveDate, TimeZone};
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use webkit::prelude::*;

thread_local! {
    /// Whether conversations show their details at the side.
    static DETAILS_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// A bubble drawn in a conversation, by its message's id.
pub type Drawn = (String, glib::WeakRef<gtk::Box>);

/// A message as it is drawn in a conversation, kept while it looks the same:
/// drawn anew, a formatted one flashes as its page loads.
struct Placed {
    message: Value,
    /// Whether its writer's picture is beside it, where there is room for one.
    picture: Option<bool>,
    /// What the conversation has of it, around its bubble.
    place: glib::WeakRef<gtk::Widget>,
    row: glib::WeakRef<gtk::Box>,
}

/// Take what shows `message` out of `placed`, if it would be drawn the same.
fn take_placed(
    placed: &mut Vec<Placed>,
    message: &Value,
    picture: Option<bool>,
) -> Option<(gtk::Widget, gtk::Box)> {
    let at = placed.iter().position(|one| {
        one.message["id"] == message["id"]
            && one.picture == picture
            && crate::refresh::looks_same(&one.message, message)
    })?;
    let one = placed.remove(at);
    Some((one.place.upgrade()?, one.row.upgrade()?))
}

/// Make `children` what `parent` has, in their order. Those it has already
/// stay in it: taken out and put back, a page would flash.
fn arrange(parent: &gtk::Box, children: &[gtk::Widget]) {
    let mut child = parent.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if !children.contains(&widget) {
            parent.remove(&widget);
        }
    }
    let mut before: Option<&gtk::Widget> = None;
    for widget in children {
        if widget.parent().is_none() {
            parent.insert_child_after(widget, before);
        } else if widget.prev_sibling().as_ref() != before {
            parent.reorder_child_after(widget, before);
        }
        before = Some(widget);
    }
}

/// How a conversation's bubbles show their messages: the text the core reads
/// out of them, or each message's original formatting.
pub(super) type ShowFormatted = Rc<dyn Fn(bool)>;

/// Draws the details panel again, when it is open.
pub(super) type Redraw = Rc<dyn Fn()>;

/// Where a mail thread lives. Its id is "account#folder#t.<key>", the key in
/// URL-safe base64, as the desktop app's bridge reads it. A message without
/// a Message-ID is a thread of its own: "account#folder#<uid>", its key
/// "uid:<uid>".
#[derive(Clone)]
pub struct MailThread {
    pub account: String,
    pub folder: String,
    pub key: String,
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

    /// Whether `other` is this conversation, seen from any folder. A UID tells
    /// a message in its own folder only.
    pub fn is_same(&self, other: &MailThread) -> bool {
        self.account == other.account
            && self.key == other.key
            && (self.folder == other.folder || !self.key.starts_with("uid:"))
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
                .icon_name("meron-mail-read-symbolic")
                .title(&subject)
                .description(t("gnome.reader.unsupported"))
                .build();
            self.show(
                &thread_id,
                &status,
                &subject,
                "meron-mail-read-symbolic",
                target,
            );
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
            let since = self.board.marks.now();
            let messages = match self.core.call("messages.thread", params).await {
                Ok(result) => result["messages"].as_array().cloned().unwrap_or_default(),
                Err(err) => {
                    self.toasts.add_toast(adw::Toast::new(&err));
                    return;
                }
            };
            // A draft shows until it is gone: come back after all, it would be
            // taken for one being written elsewhere.
            let (mut drafts, mut others): (Vec<_>, Vec<_>) =
                messages.into_iter().partition(is_draft);
            self.board.marks.drop_removed(&mut others, since);
            others.append(&mut drafts);
            others.sort_by_key(|message| message["date"].as_i64().unwrap_or(0));
            let messages = others;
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
            self.show(
                &thread_id,
                &view,
                &subject,
                "meron-mail-read-symbolic",
                target,
            );

            // Opening a conversation reads it, as in Gmail: at once, or once
            // it was looked at for as long as Preferences says.
            if thread["unread_count"].as_u64().unwrap_or(0) > 0
                && let Some(seconds) = self.prefs.read_after()
                && looked_at(view, seconds).await
                && let Err(err) = self.try_mark(&thread, Mark::Read(true)).await
                // Nobody asked for it: without a connection, it can be read.
                && !crate::i18n::is_unreachable(&err)
            {
                self.say(&plain(&err));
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
        // With the replies still on their way, or that failed.
        self.replies_found(messages);
        let messages = &self.replies.among(ids, messages);
        let (reply, _) = self.answer_conversation(&ids.account, messages, subject);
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
        column.set_margin_top(floating::TOOLBAR_COVER + 14);
        let room = conversation_column(&column);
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
        // Set as only messages changed: the next drawing keeps the bubbles of
        // those that didn't.
        let keeps = Rc::new(Cell::new(false));
        // Meron's other layout: each message as wide as the conversation, the
        // read ones but the newest closed to a line.
        let stack: Rc<RefCell<Option<Rc<Stack>>>> = Rc::default();
        let fill: ShowFormatted = {
            let stack = stack.clone();
            let (w, bubbles, messages) = (self.clone(), bubbles.clone(), messages.clone());
            let shows_formatted = shows_formatted.clone();
            let (bodies, search, rows) = (bodies.clone(), search.clone(), rows.clone());
            let (ids, thread_id) = (ids.clone(), thread_id.to_string());
            let (keeps, placed) = (keeps.clone(), RefCell::new(Vec::<Placed>::new()));
            Rc::new(move |formatted| {
                let same_look = shows_formatted.replace(formatted) == formatted;
                // Another layout may have been chosen since.
                let relaid = w.prefs.stacks() != stack.borrow().is_some();
                let mut old = placed.take();
                if !keeps.replace(false) || !same_look || relaid {
                    old.clear();
                    search.clear();
                }
                let mut children: Vec<gtk::Widget> = Vec::new();
                rows.borrow_mut().clear();
                if relaid {
                    let new = || Rc::new(Stack::new(&messages.borrow()));
                    stack.replace(w.prefs.stacks().then(new));
                }
                let stack = stack.borrow().clone();
                if let Some(stack) = &stack {
                    stack.arrived(&messages.borrow());
                }
                let mut day: Option<NaiveDate> = None;
                // A feed's items all come from the feed.
                let several = stack.is_none()
                    && !w
                        .account(&ids.account)
                        .is_some_and(|account| super::is_feeds(&account))
                    && several_wrote(&messages.borrow());
                // Who wrote the bubble above, on the same day.
                let mut above: Option<(String, String)> = None;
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
                                &super::i18n::date(this_day, "%A, %-d %B"),
                                &["caption-heading", "dim-label"],
                            );
                            separator.set_xalign(0.5);
                            separator.add_css_class("day-separator");
                            children.push(separator.upcast());
                        }
                        day = this_day;
                        above = None;
                    }
                    let id = str_of(message, "id");
                    let writer = other_writer(message);
                    let picture = (several && writer.is_some()).then(|| writer != above);
                    above = writer;
                    if let Some((place, row)) = take_placed(&mut old, message, picture) {
                        // Hidden until drawn again.
                        place.set_visible(true);
                        row.set_visible(stack.as_ref().is_none_or(|stack| stack.is_open(&id)));
                        rows.borrow_mut().push((id, row.downgrade()));
                        placed.borrow_mut().push(Placed {
                            message: message.clone(),
                            picture,
                            place: place.downgrade(),
                            row: row.downgrade(),
                        });
                        children.push(place);
                        continue;
                    }
                    search.forget(&id);
                    let edit = (is_draft(message) && ids.account != "local").then(|| {
                        let (w, of, thread_id) = (w.clone(), ids.clone(), thread_id.clone());
                        let id = str_of(message, "message_id");
                        Rc::new(move || w.clone().edit_shown_draft(&of, &thread_id, &id))
                            as Rc<dyn Fn()>
                    });
                    let drawn = Rc::downgrade(&rows);
                    let among = Among {
                        reveal: Some(Rc::new(move |id, shown| {
                            if let Some(rows) = drawn.upgrade() {
                                let rows = rows.borrow().clone();
                                reveal_row(&rows, id, shown);
                            }
                        })),
                        ids: Some(ids.clone()),
                        messages: Rc::downgrade(&messages),
                        edit,
                        ..Among::default()
                    };
                    let row = w.bubble(message, formatted, &bodies, &search, among);
                    let place: gtk::Widget = match &stack {
                        Some(stack) => {
                            let place = stack.place(message, &row);
                            // Opened or closed, it does so where it is.
                            let bodies = Rc::downgrade(&bodies);
                            row.connect_visible_notify(move |_| {
                                if let Some(bodies) = bodies.upgrade() {
                                    bodies.hold();
                                }
                            });
                            place.upcast()
                        }
                        None => {
                            if let Some(first) = picture {
                                row.prepend(&w.writer_picture(message, first));
                            }
                            Side::new(&row, message["outgoing"] == true).upcast()
                        }
                    };
                    rows.borrow_mut().push((id, row.downgrade()));
                    placed.borrow_mut().push(Placed {
                        message: message.clone(),
                        picture,
                        place: place.downgrade(),
                        row: row.downgrade(),
                    });
                    children.push(place);
                }
                arrange(&bubbles, &children);
                let order: Vec<String> = rows.borrow().iter().map(|(id, _)| id.clone()).collect();
                search.arrange(&order);
                if let Some(stack) = &stack {
                    stack.arrange(&order);
                }
                bodies.drawn(&rows.borrow());
                // Searched again, in what is drawn now.
                search.run();
            })
        };
        let formatted_first = self.shows_formatting(&ids.account);
        fill(formatted_first);
        if let Some(id) = fold::opens_at(&messages.borrow()) {
            bodies.start_at(id, &rows.borrow());
        }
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
            let keeps = keeps.clone();
            let arrivals = Rc::new(crate::refresh::Arrivals::new(
                w.clone(),
                ids,
                messages.clone(),
                bodies.clone(),
                rows.clone(),
                changed.clone(),
            ));
            let params = with(ids.params(), json!({ "thread_id": thread_id, "limit": 50 }));
            // Changes come in bursts, and one read may overtake another.
            let (queued, asked) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0u64)));
            // Those being deleted: one refused is shown again, a draft too.
            let held: Rc<RefCell<Vec<Value>>> = Rc::default();
            Rc::new(move || {
                let held = held.clone();
                if queued.replace(true) {
                    return;
                }
                let (w, fill, messages) = (w.clone(), fill.clone(), messages.clone());
                let (bodies, rows, changed) = (bodies.clone(), rows.clone(), changed.clone());
                let (params, shows_formatted) = (params.clone(), shows_formatted.clone());
                let (queued, asked) = (queued.clone(), asked.clone());
                let (arrivals, keeps) = (arrivals.clone(), keeps.clone());
                glib::spawn_future_local(async move {
                    glib::timeout_future(std::time::Duration::from_millis(300)).await;
                    queued.set(false);
                    let Some(w) = w.upgrade() else { return };
                    let this = asked.get() + 1;
                    asked.set(this);
                    let since = w.board.marks.now();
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
                    let mut read = read["messages"].as_array().cloned().unwrap_or_default();
                    w.replies_found(&read);
                    w.board.marks.drop_removed(&mut read, since);
                    let before = messages.borrow().clone();
                    let mut stay = before.clone();
                    w.board.marks.drop_removed(&mut stay, since);
                    let removed = stay.len() < before.len();
                    let mut held = held.borrow_mut();
                    held.extend(before.into_iter().filter(|one| !stay.contains(one)));
                    let back = w.board.marks.take_refused(&mut held);
                    drop(held);
                    let removed = removed || !back.is_empty();
                    stay.extend(back);
                    let failed = w.replies.take_failed(&mut stay);
                    let (mut merged, differs) = crate::refresh::merge(&stay, read, more);
                    merged.extend(failed);
                    merged.sort_by_key(|message| message["date"].as_i64().unwrap_or(0));
                    let differs = differs || removed;
                    let arrived = crate::refresh::arrived(&messages.borrow(), &merged);
                    let newest = |all: &[Value]| all.last().map(|one| str_of(one, "id"));
                    let follows = newest(&messages.borrow()) != newest(&merged);
                    let marked = crate::refresh::marked(&messages.borrow(), &merged);
                    messages.replace(merged);
                    arrivals.read_once_seen(arrived);
                    if !differs {
                        // The messages look the same, but not the button that
                        // marks them.
                        if marked && let Some(changed) = changed.upgrade() {
                            changed.borrow().iter().for_each(|redraw| redraw());
                        }
                        return;
                    }
                    let (Some(bodies), Some(rows)) = (bodies.upgrade(), rows.upgrade()) else {
                        return;
                    };
                    // Seen to its end, the conversation goes on to what came.
                    if follows && bodies.follows_end() {
                        bodies.go_to_end();
                    }
                    let place = bodies.place(&rows.borrow());
                    keeps.set(true);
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
        let relaid: Rc<dyn Fn()> = {
            let (fill, shows_formatted) = (Rc::downgrade(&fill), shows_formatted.clone());
            let (bodies, rows) = (Rc::downgrade(&bodies), Rc::downgrade(&rows));
            Rc::new(move || {
                let (Some(fill), Some(bodies), Some(rows)) =
                    (fill.upgrade(), bodies.upgrade(), rows.upgrade())
                else {
                    return;
                };
                let place = bodies.place(&rows.borrow());
                fill(shows_formatted.get());
                if let Some((id, y)) = place
                    && let Some((_, row)) = rows.borrow().iter().find(|(of, _)| *of == id)
                    && let Some(row) = row.upgrade()
                {
                    // The one being read stays open, where it was.
                    row.set_visible(true);
                    bodies.keep_place(&row, y);
                }
            })
        };
        self.layout_watches.add(&relaid);
        // A reply shows as it goes out, and stays if it fails.
        let replies: crate::outgoing::View = {
            let (fill, messages) = (Rc::downgrade(&fill), Rc::downgrade(&messages));
            let (bodies, rows) = (Rc::downgrade(&bodies), Rc::downgrade(&rows));
            let (changed, shows_formatted) = (Rc::downgrade(&changed), shows_formatted.clone());
            let keeps = keeps.clone();
            Rc::new(move |change| {
                let (Some(fill), Some(messages)) = (fill.upgrade(), messages.upgrade()) else {
                    return;
                };
                let (Some(bodies), Some(rows)) = (bodies.upgrade(), rows.upgrade()) else {
                    return;
                };
                // Going out, it is shown wherever the conversation was
                // scrolled to.
                let to_end =
                    matches!(change, crate::outgoing::Change::Goes(..)) || bodies.follows_end();
                let place = bodies.place(&rows.borrow()).filter(|_| !to_end);
                let differs = crate::outgoing::apply(&mut messages.borrow_mut(), change);
                if differs {
                    keeps.set(true);
                    fill(shows_formatted.get());
                }
                if to_end {
                    bodies.go_to_end();
                } else if differs
                    && let Some((id, y)) = place
                    && let Some((_, row)) = rows.borrow().iter().find(|(of, _)| *of == id)
                    && let Some(row) = row.upgrade()
                {
                    bodies.keep_place(&row, y);
                }
                if differs && let Some(changed) = changed.upgrade() {
                    changed.borrow().iter().for_each(|redraw| redraw());
                }
            })
        };
        self.replies.watch(ids, &replies, &messages);
        let kept = changed.clone();
        bubbles.connect_destroy(move |_| {
            let _ = (&watch, &relaid, &replies, &kept);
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

        // As in Meron, Local Folders have no box: they send nothing
        // themselves, so an answer is written in the full editor.
        let reply = (ids.account != "local")
            .then(|| self.reply_box(ids, subject, &messages, &changed))
            .map(|(place, action, files)| {
                conversation.insert_action_group("reply", Some(&action));
                // What draws the bubbles lives as long as the box. Not as long as
                // they do: it holds them.
                let kept = fill.clone();
                place.connect_destroy(move |_| {
                    let _ = (&kept,);
                });
                (place, files)
            });
        let (reply, reply_files) = reply.unzip();
        // The box, or the buttons in its place. With neither, the box comes
        // when it is asked for by its key.
        let footer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let choice = self.prefs.footer();
        if let Some(reply) = &reply {
            footer.append(reply);
        }
        if choice == "actions" {
            let picked = self.prefs.footer_buttons();
            let bar = action_bar(&picked, &actions, &more, || self.move_button(ids));
            let has_any = bar.first_child().is_some();
            bar.set_visible(has_any);
            footer.append(&bar);
            if let Some(reply) = &reply {
                reply.connect_visible_notify(move |reply| {
                    bar.set_visible(has_any && !reply.is_visible());
                });
            }
        }
        let width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        width.add_widget(&column);
        width.add_widget(&footer);

        actions.prepend(&self.close_button());
        // The details, in a panel at the side, as in Meron.
        let details = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text(t("chat.conversationDetails").to_string())
            .build();
        details.set_widget_name(hotkeys::DETAILS);
        details.add_css_class("flat");
        details.add_css_class("circular");
        more.prepend(&details);
        more.prepend(&thread_search::search_field(&search));
        floating::toolbar(&conversation, &actions, &more);
        floating::footer(&conversation, &scroll, &footer, &end);
        if let Some(files) = reply_files {
            drop_area(&conversation, Drags::FromOutside, &self.toasts, files);
        }
        // The box itself, not the veil around it, which still shows through.
        bodies.set_covers(floating::TOOLBAR_COVER, &footer);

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
                look: {
                    let (w, messages) = (self.clone(), messages.clone());
                    Rc::new(move |key: &str| {
                        let messages = messages.borrow().clone();
                        w.show_attached(&messages, key);
                    })
                },
                tell: Rc::new(move |text: &str| teller.say(text)),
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

    /// The name and address mail from `account` goes out with, from its
    /// address `from`, or its own when empty.
    pub(super) fn own_name(&self, account: &str, from: &str) -> (String, String) {
        let accounts = self.accounts.borrow();
        let Some(account) = accounts.iter().find(|a| str_of(a, "id") == account) else {
            return (String::new(), from.to_string());
        };
        let own = str_of(account, "display_name");
        let alias = account["aliases"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|alias| !from.is_empty() && str_of(alias, "email").eq_ignore_ascii_case(from));
        match alias {
            Some(alias) => {
                let name = Some(str_of(alias, "name")).filter(|name| !name.is_empty());
                (name.unwrap_or(own), from.to_string())
            }
            None => (own, str_of(account, "email")),
        }
    }
}

impl Window {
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
            self.say(t("composer.draftUnreadable"));
            return false;
        }
        let keeper = Keeper::of(&self.core, &ids.account, &id);
        let (attachments, missing) = self.copy_files(draft, &keeper).await;
        if !wanted_still() {
            return false;
        }
        // Saved without one, the draft would lose it.
        if let Some(err) = missing {
            self.say(&because(t("composer.draftUnreadable"), &err));
            return false;
        }
        // Opened by another click meanwhile.
        if self.show_writing(&id) {
            return true;
        }
        let (opened, formatted) = with_formatting(draft, crate::drafts::reopened(draft));
        self.compose_from(
            Draft {
                account: ids.account.clone(),
                attachments,
                ..opened
            },
            Opening {
                keeper: Some(keeper),
                signed: true,
                addressed: true,
                formatted,
            },
        )
    }

    /// Copies of a message's files for the message `keeper` keeps, which drops
    /// them with it, and why the first of any missing couldn't be had.
    async fn copy_files(
        &self,
        message: &Value,
        keeper: &Rc<Keeper>,
    ) -> (Vec<Attached>, Option<String>) {
        let (mut wanted, mut missing) = (Vec::new(), None);
        for file in message["attachments"].as_array().into_iter().flatten() {
            let key = str_of(file, "key");
            match self.core.fetch_media(&key).await {
                Ok(source) => {
                    let root = self.core.profile.draft_files(&key);
                    wanted.push((source, root, file.clone()));
                }
                Err(_) => {
                    let why = t("mobile.status.attachmentNotCached").to_string();
                    missing.get_or_insert(why);
                }
            }
        }
        // Copied: the core drops its own as each save replaces the draft.
        let copied = gio::spawn_blocking(move || {
            let (mut copies, mut failed) = (Vec::new(), None);
            for (source, root, file) in wanted {
                match crate::files::copy_out(&source, &root, &str_of(&file, "filename")) {
                    Ok(path) => copies.push((path, file)),
                    Err(err) => {
                        failed.get_or_insert(err.to_string());
                    }
                }
            }
            (copies, failed)
        })
        .await;
        let (copies, failed) =
            copied.unwrap_or_else(|_| (Vec::new(), Some(t("mcp.failed").to_string())));
        keeper.owns_files(copies.iter().map(|(path, _)| path.clone()).collect());
        let files = copies
            .iter()
            .map(|(path, file)| Attached {
                path: path.to_string_lossy().into_owned(),
                name: str_of(file, "filename"),
                mime: str_of(file, "mime"),
                size: std::fs::metadata(path).map_or(0, |info| info.len()),
            })
            .collect();
        (files, missing.or(failed))
    }

    /// Open a message in the editor as a new one, its files with it.
    pub fn edit_as_new(self: &Rc<Self>, message: &Value) {
        let (w, message) = (self.clone(), message.clone());
        glib::spawn_future_local(async move {
            let keeper = Keeper::new(&w.core);
            let (attachments, missing) = w.copy_files(&message, &keeper).await;
            let (draft, formatted) = with_formatting(&message, crate::drafts::as_new(&message));
            let account = w.account(&draft.account);
            let from = account.map(|account| crate::compose::sent_from(&account, &message));
            w.come_forward();
            let opened = w.compose_from(
                Draft {
                    from: from.unwrap_or_default(),
                    attachments,
                    ..draft
                },
                Opening {
                    keeper: Some(keeper),
                    signed: true,
                    formatted,
                    ..Opening::default()
                },
            );
            // The rest is there to send.
            if let Some(why) = missing.filter(|_| opened) {
                w.say(&because(t("chat.filesNotAttached"), &why));
            }
        });
    }

    /// Pass on the latest of `messages`, its files with it.
    pub fn forward(self: &Rc<Self>, account: &str, messages: &[Value], subject: &str) {
        let draft = Draft::forward(account, messages, subject);
        let Some(message) = crate::compose::forwarded(messages).cloned() else {
            self.compose(draft);
            return;
        };
        let w = self.clone();
        glib::spawn_future_local(async move {
            let keeper = Keeper::new(&w.core);
            let (attachments, missing) = w.copy_files(&message, &keeper).await;
            // None is left out of one meant to be plain text.
            let (draft, formatted) = match w.prefs.format() {
                "plain" => (draft, false),
                _ => crate::compose::with_forwarded_formatting(&message, draft),
            };
            w.come_forward();
            let opened = w.compose_from(
                Draft {
                    attachments,
                    ..draft
                },
                Opening {
                    keeper: Some(keeper),
                    formatted,
                    ..Opening::default()
                },
            );
            // The rest is there to send.
            if let Some(why) = missing.filter(|_| opened) {
                w.say(&because(t("chat.filesNotAttached"), &why));
            }
        });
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
                    self.say(&plain(&err));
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
                None => self.say(t("composer.status.draftChangedElsewhere")),
            }
        });
    }

    // feature: mail.save-attachment
    /// Save an attachment where the user picks, copied from the file the core
    /// keeps for it.
    pub fn save_attachment(self: &Rc<Self>, key: &str, filename: &str) {
        if self.core.media_file(key).is_none() {
            return self.say(t("mobile.status.attachmentNotCached"));
        }
        let key = key.to_string();
        let dialog = gtk::FileDialog::builder()
            // The mail's own words for it, and never a path.
            .initial_name(crate::files::plain_name(filename))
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
                        Err(err) => return w.say(&plain(&err)),
                    };
                    let (copy, _progress) = gio::File::for_path(&source).copy_future(
                        &target,
                        gio::FileCopyFlags::OVERWRITE,
                        glib::Priority::DEFAULT,
                    );
                    match copy.await {
                        Ok(()) => {
                            let name = target.basename().unwrap_or_default();
                            w.say(&tf(
                                "chat.savedAttachment",
                                &[("filename", &name.display())],
                            ));
                        }
                        Err(err) => w.say(err.message()),
                    }
                });
            },
        );
    }

    /// One message as a bubble: the other side's on the left, yours on the
    /// right, drafts dashed. `formatted` shows its
    /// original formatting where it has any, else the text the core reads out
    /// of it.
    pub fn bubble(
        self: &Rc<Self>,
        message: &Value,
        formatted: bool,
        bodies: &Rc<Bodies>,
        search: &ThreadSearch,
        among: Among,
    ) -> gtk::Box {
        let html = str_of(message, "body_html");
        let formatted = formatted && !html.is_empty();
        let id = str_of(message, "id");
        let outgoing = message["outgoing"].as_bool().unwrap_or(false);
        let date = message["date"].as_i64().unwrap_or(0);
        fold::adopt_sent_copy(&id, outgoing, &str_of(message, "body"), date);
        let (fold, body) = FoldBox::new(&id, bodies);
        fold.reach_edge();
        if self.prefs.stacks() || among.alone {
            // Closed to a line instead, as in Meron, or on its own.
            fold.show_whole();
        }
        let mut remote = None;
        let mut page = None;
        if formatted {
            let shown = if self.shows_remote(message) {
                crate::remote::allowed(&html)
            } else {
                html.clone()
            };
            let blocked = crate::remote::is_blocked(&shown);
            let whole = Rc::new(RefCell::new(shown));
            let account = str_of(message, "account_id");
            let web = self.mail_html_view(whole.clone(), &account, &fold);
            crate::web_page::say_where_links_go(&web, &bodies.address);
            search.add_page(&web, &id, &fold);
            page = Some(web.clone());
            if crate::remote::may_load(message) && blocked {
                let page = web.downgrade();
                let html = crate::remote::allowed(&html);
                remote = Some(self.remote_button(message, move || {
                    if let Some(page) = page.upgrade() {
                        page.load_html(&html, Some(MAIL_BASE));
                        whole.replace(html.clone());
                    }
                }));
            }
        } else {
            plain_body(message, &fold, Some(search));
        }
        // In the traditional layout the menu is always there, beside the time.
        let menu = self.message_menu(message, &among);
        let beside_time = self.prefs.stacks().then_some(&menu);
        let card = bubble_card(
            message,
            &body,
            formatted,
            &self.addressed_button(message),
            beside_time,
        );
        self.offer_message_menu(message, &among, &card, page.as_ref());
        open_from_header(&card, &fold);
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
            // Behind the time, until it is used.
            let time = match beside_time {
                Some(menu) => menu.prev_sibling(),
                None => head.last_child(),
            };
            head.insert_child_after(&remote, time.as_ref());
        }
        let code = str_of(message, "verification_code");
        if !code.is_empty() {
            card.insert_child_after(&self.code_button(&code), card.first_child().as_ref());
        }
        if message["invite"].is_object() {
            card.insert_child_after(&self.invite_card(message), card.first_child().as_ref());
        }
        let files = self.attachment_list(message, &html, &among);
        if let Some(files) = files {
            card.append(&files);
        }
        card.append(&self.reaction_line(message));
        if let Some(line) = self.reply_line(&id) {
            card.append(&line);
        }
        if let Some(edit) = among.edit.clone() {
            let button = gtk::Button::builder()
                .label(t("chat.actions.openDraft"))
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
        // Beside its writer's name in the traditional layout. A chat's bubble
        // gets one where several wrote (see `writer_picture`).
        if !outgoing && self.prefs.stacks() {
            let avatar = crate::avatar::new(32, Some(&sender_name(message)), true);
            self.picture(&avatar, &str_of(message, "from_addr"));
            avatar.set_valign(gtk::Align::End);
            row.append(&avatar);
        }
        if beside_time.is_some() {
            row.append(&card);
        } else {
            row.append(&self.with_actions(message, &among, &card, &menu));
        }
        row
    }

    /// The room beside a chat's bubble where several wrote, with its writer's
    /// avatar on the `first` of theirs in a row, as in a group chat.
    fn writer_picture(self: &Rc<Self>, message: &Value, first: bool) -> gtk::Box {
        let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
        place.set_size_request(28, -1);
        if first {
            let avatar = crate::avatar::new(28, Some(&sender_name(message)), true);
            self.picture(&avatar, &str_of(message, "from_addr"));
            place.append(&avatar);
        }
        place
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
            .tooltip_text(t("notification.actionCopyCode"))
            .halign(gtk::Align::Start)
            .build();
        let (w, code) = (Rc::downgrade(self), code.to_string());
        button.connect_clicked(move |button| {
            button.clipboard().set_text(&code);
            if let Some(w) = w.upgrade() {
                w.say(t("notification.codeCopied"));
            }
        });
        button
    }

    /// A message's files, each opened with a click, or saved. Images its formatting
    /// already shows inline aren't counted, as in Meron.
    fn attachment_list(
        self: &Rc<Self>,
        message: &Value,
        html: &str,
        among: &Among,
    ) -> Option<gtk::FlowBox> {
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
                t("chat.attachment").to_string()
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
                    tf("chat.openFile", &[("filename", &name)])
                } else {
                    tf("chat.saveFile", &[("filename", &name)])
                })
                .build();
            if key.is_empty() {
                button.set_sensitive(false);
                button.set_tooltip_text(Some(if file["sent"].as_bool().unwrap_or(false) {
                    t("folders.roles.sent")
                } else if file["oversized"].as_bool().unwrap_or(false) {
                    t("chat.tooLargeToKeep")
                } else {
                    t("mobile.status.attachmentNotCached")
                }));
            }
            let (w, opening, named) = (self.clone(), key.clone(), name.clone());
            if crate::gallery::is_picture(file) && opens {
                // Among the others of its conversation, where it is in one.
                let (own, all) = (message.clone(), among.messages.clone());
                button.connect_clicked(move |_| {
                    let all = all.upgrade().map(|all| all.borrow().clone());
                    w.show_attached(&all.unwrap_or_else(|| vec![own.clone()]), &opening);
                });
            } else {
                button.connect_clicked(move |_| w.open_attachment(&opening, &named));
            }
            if !key.is_empty() {
                self.drag_attachment(&button, &key, &name);
            }
            if !opens {
                list.append(&button);
                continue;
            }
            let save = gtk::Button::from_icon_name("document-save-symbolic");
            save.set_tooltip_text(Some(&tf("chat.saveFile", &[("filename", &name)])));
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

/// Say in a bubble's head whom the message went to.
fn head_recipients(head: &gtk::Box, message: &Value) {
    let to = crate::addressed::recipients(message);
    if !to.is_empty() {
        let to = label(
            &tf("chat.toRecipients", &[("recipients", &to)]),
            &["caption", "dim-label"],
        );
        to.set_max_width_chars(40);
        head.append(&to);
    }
}

/// `draft` with the formatting `message` has, where it can be edited here, and
/// whether it has some that can't.
fn with_formatting(message: &Value, mut draft: Draft) -> (Draft, bool) {
    let html = str_of(message, "body_html");
    let mut formatted = crate::drafts::has_formatting(&html);
    if formatted && let Some(lines) = crate::rich::from_html(&html) {
        // All of it can be edited here.
        formatted = false;
        draft.body = crate::rich::plain(&lines);
        draft.rich = Some(lines);
    }
    (draft, formatted)
}

/// Does something with the message it is given.
pub type OnMessage = Rc<dyn Fn(&Value)>;

/// Shows the bubble of the message of an ID, or hides it.
pub type Reveal = Rc<dyn Fn(&str, bool)>;

/// The conversation a bubble is drawn in, for what its menu says and does.
#[derive(Clone, Default)]
pub struct Among {
    pub ids: Option<MailThread>,
    /// Its messages, as they are now.
    pub messages: std::rc::Weak<RefCell<Vec<Value>>>,
    /// Opens it in the editor, for a draft.
    pub edit: Option<Rc<dyn Fn()>>,
    /// Marks the message it is given as read, where that takes more than its
    /// own thread.
    pub read: Option<OnMessage>,
    /// Opens the message's thread, where it is drawn among those of others.
    pub open: Option<Rc<dyn Fn()>>,
    /// Shows a message's bubble or hides it, by its ID, until all are drawn
    /// again.
    pub reveal: Option<Reveal>,
    /// Shown on its own, in its tab or window: whole, as in Meron, and what
    /// is done there leaves its bubble's fold alone.
    pub alone: bool,
}

/// Show the bubble of the message `id` among `rows`, or hide it.
pub fn reveal_row(rows: &[Drawn], id: &str, shown: bool) {
    let row = rows.iter().find(|(of, _)| of == id);
    if let Some(row) = row.and_then(|(_, row)| row.upgrade()) {
        // Stacked, its line goes with it.
        match row
            .parent()
            .filter(|_| row.has_css_class(crate::stack::STACKED))
        {
            Some(place) => place.set_visible(shown),
            None => row.set_visible(shown),
        }
    }
}

impl Among {
    /// `message` as it is by now.
    pub fn now(&self, message: &Value) -> Value {
        let messages = self.messages.upgrade();
        let now = messages.and_then(|messages| {
            let messages = messages.borrow();
            let mut all = messages.iter();
            all.find(|one| one["id"] == message["id"]).cloned()
        });
        now.unwrap_or_else(|| message.clone())
    }

    /// Say of `message` what was just asked, before the core has told.
    pub fn note(&self, message: &Value, change: impl Fn(&mut Value)) {
        if let Some(messages) = self.messages.upgrade() {
            let mut messages = messages.borrow_mut();
            let mut all = messages.iter_mut();
            if let Some(one) = all.find(|one| one["id"] == message["id"]) {
                change(one);
            }
        }
    }
}

/// The bubble's card: who wrote it and when, then the message, as text or in
/// `web` with its original formatting.
/// A double-click on the header of a bubble's `card` opens its body when cut
/// short, and puts it back as long messages show when whole (see
/// [`FoldBox::header`]). The header is the bubble's top, its padding
/// included, as the reader sees it; its buttons keep their own clicks.
fn open_from_header(card: &gtk::Box, fold: &FoldBox) {
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .build();
    let fold = fold.downgrade();
    click.connect_pressed(move |click, presses, x, y| {
        let (Some(card), Some(fold)) = (click.widget(), fold.upgrade()) else {
            return;
        };
        if presses != 2 {
            return;
        }
        let Some(head) = card.first_child() else {
            return;
        };
        let below_head = head
            .compute_bounds(&card)
            .is_none_or(|bounds| y > f64::from(bounds.y() + bounds.height()));
        let on_button = card
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|picked| {
                picked.is::<gtk::Button>()
                    || picked.ancestor(gtk::Button::static_type()).is_some()
                    || picked.ancestor(gtk::MenuButton::static_type()).is_some()
            });
        if below_head || on_button {
            return;
        }
        click.set_state(gtk::EventSequenceState::Claimed);
        fold.header();
    });
    card.add_controller(click);
}

fn bubble_card(
    message: &Value,
    body: &gtk::Box,
    formatted: bool,
    details: &gtk::MenuButton,
    menu: Option<&gtk::MenuButton>,
) -> gtk::Box {
    let outgoing = message["outgoing"].as_bool().unwrap_or(false);
    let draft = str_of(message, "folder_role") == "drafts";
    let name = sender_name(message);
    let date = message["date"].as_i64().unwrap_or(0);
    let time = Local
        .timestamp_opt(date, 0)
        .single()
        .map(|when| super::region::time(when.time()))
        .unwrap_or_default();

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    if outgoing {
        head_recipients(&head, message);
    } else {
        head.append(&label(&name, &["sender"]));
        // Others got it too: said, so a reply to all is thought of.
        if message["reply"]["all_adds_recipients"] == true {
            head_recipients(&head, message);
        }
    }
    head.append(details);
    if draft {
        head.append(&label(t("chat.draft"), &["caption-heading", "accent"]));
    }
    let when = label(&time, &["caption", "dim-label"]);
    when.set_hexpand(true);
    when.set_xalign(1.0);
    head.append(&when);
    if let Some(menu) = menu {
        head.append(menu);
    }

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

/// The buttons the user picked, in a row under the conversation, for who chose
/// them instead of the box. Each is the conversation's own action, in the
/// pills at its top or their menu; `mover` makes the one that has a list.
fn action_bar(
    picked: &[&str],
    actions: &gtk::Box,
    more: &gtk::Box,
    mover: impl Fn() -> gtk::MenuButton,
) -> adw::WrapBox {
    let bar = adw::WrapBox::builder()
        .child_spacing(2)
        .align(0.5)
        .halign(gtk::Align::Center)
        .css_classes(["toolbar-pill"])
        .build();
    for id in picked {
        if *id == "move" {
            let button = mover();
            let look = adw::ButtonContent::builder()
                .icon_name(button.icon_name().unwrap_or_default())
                .label(button.tooltip_text().unwrap_or_default())
                .build();
            button.set_child(Some(&look));
            button.set_direction(gtk::ArrowType::Up);
            button.remove_css_class("circular");
            bar.append(&button);
            continue;
        }
        // Not every conversation has each.
        let name = hotkeys::tool_name(id);
        let own = [more, actions]
            .into_iter()
            .find_map(|root| hotkeys::named(root.upcast_ref(), &name))
            .and_downcast::<gtk::Button>();
        let Some((own, (text, icon))) =
            own.and_then(|own| crate::palette::button_look(&own).map(|look| (own, look)))
        else {
            continue;
        };
        let look = adw::ButtonContent::builder()
            .icon_name(icon)
            .label(text)
            .build();
        let button = gtk::Button::builder().child(&look).build();
        button.add_css_class("flat");
        if *id == "delete" {
            button.add_css_class("error");
        }
        // A star says what pressing it would do now.
        let look = look.downgrade();
        own.connect_tooltip_text_notify(move |own| {
            if let (Some(look), Some((text, icon))) =
                (look.upgrade(), crate::palette::button_look(own))
            {
                look.set_label(&text);
                look.set_icon_name(&icon);
            }
        });
        if *id == "replyAll" {
            // It comes and goes with whom it would add.
            own.bind_property("visible", &button, "visible")
                .sync_create()
                .build();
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

/// A message's text, in the size and leading mail_web.rs gives a page.
pub(crate) fn body_label(text: &str) -> gtk::Label {
    use crate::prefs;
    let size = gtk::pango::AttrList::new();
    size.insert(gtk::pango::AttrFloat::new_scale(prefs::message_scale()));
    size.insert(gtk::pango::AttrInt::new_line_height_absolute(
        (prefs::message_line() * f64::from(gtk::pango::SCALE)).round() as i32,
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

/// Lets the text of `label` be selected, and copied. It takes the focus only
/// once clicked: given it otherwise, as a conversation opens, it would come up
/// all selected.
pub(crate) fn selectable_once_clicked(label: &gtk::Label) {
    label.set_selectable(true);
    label.set_can_focus(false);
    let click = gtk::GestureClick::builder()
        .button(0)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    // Before the label's own handling of the click, which takes the focus.
    click.connect_pressed(|click, _, _, _| {
        if let Some(label) = click.widget() {
            label.set_can_focus(true);
        }
    });
    label.add_controller(click);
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
            body_label(t("chat.noText"))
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
        t("chat.hideQuotedText")
    } else {
        t("chat.showQuotedText")
    }));
    let weak = fold.downgrade();
    let shown = quote.clone();
    toggle.connect_toggled(move |toggle| {
        let Some(fold) = weak.upgrade() else { return };
        let open = toggle.is_active();
        toggle.set_tooltip_text(Some(if open {
            t("chat.hideQuotedText")
        } else {
            t("chat.showQuotedText")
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
/// Meron lists them on hover, which GNOME has no menus for. `whole` gives the
/// reply with the `copies` in it. None when it has nobody to go to. Also gives
/// what has the next reply start with whom it usually copies in.
pub(super) fn recipients_line(
    whole: impl Fn() -> Draft + Clone + 'static,
    copies: Rc<Copies>,
    full: gtk::Button,
    lock: &Rc<Lock>,
) -> Option<(gtk::Widget, Rc<dyn Fn()>)> {
    if whole().to.trim().is_empty() {
        return None;
    }
    let shown = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();
    let show = {
        let (shown, lock) = (shown.clone(), lock.clone());
        move || {
            lock.rerouted();
            let Draft { to, cc, bcc, .. } = whole();
            let fields = [
                (t("composer.fields.to"), &to),
                (t("composer.fields.cc"), &cc),
                (t("composer.fields.bcc"), &bcc),
            ];
            let markup: Vec<String> = fields
                .iter()
                .filter(|(_, list)| !list.trim().is_empty())
                .map(|(field, list)| {
                    format!(
                        "<b>{}</b> {}",
                        glib::markup_escape_text(field),
                        glib::markup_escape_text(&crate::compose::summarize_addresses(list))
                    )
                })
                .collect();
            shown.set_markup(&markup.join("  "));
            // Everyone, spelled out.
            shown.set_tooltip_text(Some(&crate::compose::cc_with(&to, &[cc, bcc])));
        }
    };
    show();
    if copies.extras.is_empty() {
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
        .tooltip_text(t("chat.recipients"))
        .build();
    button.add_css_class("flat");
    button.add_css_class("recipients");
    let item = |child: &gtk::Widget| {
        let item = gtk::Button::builder().child(child).build();
        item.add_css_class("flat");
        list.append(&item);
        item
    };
    let mut items = Vec::new();
    for entry in &copies.extras {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let cc = label(t("composer.fields.cc"), &["dim-label"]);
        cc.add_css_class("heading");
        row.append(&cc);
        row.append(&label(&crate::compose::address_name(entry), &[]));
        let copy = item(row.upcast_ref());
        copy.set_tooltip_text(Some(entry));
        items.push((copy, entry.clone()));
    }
    let choice = |icon: &str, text: &str| {
        item(
            adw::ButtonContent::builder()
                .icon_name(icon)
                .label(text)
                .halign(gtk::Align::Start)
                .build()
                .upcast_ref(),
        )
    };
    let alone = choice("mail-reply-sender-symbolic", t("chat.actions.reply"));
    let everyone = choice("mail-reply-all-symbolic", t("chat.actions.replyAll"));
    // Those copied in already aren't offered, nor is what changes nothing.
    let refresh = {
        let weak: Vec<_> = items
            .iter()
            .map(|(copy, entry)| (copy.downgrade(), entry.clone()))
            .collect();
        let (copies, show) = (copies.clone(), show.clone());
        let (alone, everyone) = (alone.downgrade(), everyone.downgrade());
        Rc::new(move || {
            for (copy, entry) in &weak {
                if let Some(copy) = copy.upgrade() {
                    copy.set_visible(!copies.has(entry));
                }
            }
            let copied = copies.now().len();
            if let Some(alone) = alone.upgrade() {
                alone.set_visible(copied > 0);
            }
            if let Some(everyone) = everyone.upgrade() {
                everyone.set_visible(copies.extras.len() > copied + 1);
            }
            show();
        })
    };
    refresh();
    let on_click = |button: &gtk::Button, change: Box<dyn Fn(&Copies)>| {
        let (copies, refresh, menu) = (copies.clone(), refresh.clone(), popover.downgrade());
        button.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
            change(&copies);
            refresh();
        });
    };
    for (copy, entry) in items {
        on_click(&copy, Box::new(move |copies| copies.add(&entry)));
    }
    on_click(&alone, Box::new(|copies| copies.set_all(false)));
    on_click(&everyone, Box::new(|copies| copies.set_all(true)));
    list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let edit = choice(
        "view-fullscreen-symbolic",
        t("composer.actions.openFullEditor"),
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
        copies.start_over();
        refresh();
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
pub(super) fn taking_part(messages: &[Value]) -> String {
    let mut people: Vec<String> = Vec::new();
    for message in messages {
        // A reply just sent from here has no name yet.
        let name = sender_name(message);
        if !name.is_empty() && !people.contains(&name) {
            people.push(name);
        }
    }
    let count = tf("chat.messagesCount", &[("count", &messages.len())]);
    format!("{count} · {}", people.join(", "))
}

/// Who wrote `message`, unless it is one's own. Some services send for many
/// people from one address (GitHub notifications), so the name counts too.
fn other_writer(message: &Value) -> Option<(String, String)> {
    (message["outgoing"] != true).then(|| {
        let address = str_of(message, "from_addr").trim().to_lowercase();
        (address, str_of(message, "from_name").trim().to_string())
    })
}

/// Whether more than one other person wrote in a conversation.
fn several_wrote(messages: &[Value]) -> bool {
    let mut writers = messages.iter().filter_map(other_writer);
    let first = writers.next();
    writers.any(|writer| Some(&writer) != first.as_ref())
}

pub fn sender_name(message: &Value) -> String {
    let name = str_of(message, "from_name");
    if name.is_empty() {
        str_of(message, "from_addr")
    } else {
        name
    }
}

/// A conversation's column, as wide as its pane, as in Meron: its bubbles keep
/// their lines short themselves (see side.rs).
pub fn conversation_column(child: &impl IsA<gtk::Widget>) -> crate::readable::Readable {
    let column = crate::readable::Readable::new(child, i32::MAX);
    column.add_css_class("conversation");
    column
}

pub(super) fn round_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button.add_css_class("circular");
    button
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_message_that_looks_the_same_keeps_its_bubble() {
        let message = |id: &str, body: &str| json!({ "id": id, "body": body, "unread": true });
        let placed = || {
            vec![Placed {
                message: message("a", "Hi"),
                picture: Some(true),
                place: glib::WeakRef::new(),
                row: glib::WeakRef::new(),
            }]
        };
        let is_taken = |message: &Value, picture| {
            let mut placed = placed();
            take_placed(&mut placed, message, picture);
            placed.is_empty()
        };
        let mut read = message("a", "Hi");
        read["unread"] = json!(false);
        assert!(is_taken(&read, Some(true)));
        assert!(!is_taken(&read, Some(false)));
        assert!(!is_taken(&message("a", "Hello"), Some(true)));
        assert!(!is_taken(&message("b", "Hi"), Some(true)));
    }

    #[test]
    fn several_wrote_only_when_two_others_did() {
        let from = |name: &str, address: &str, outgoing: bool| json!({ "from_name": name, "from_addr": address, "outgoing": outgoing });
        let ann = from("Ann", "ann@example.org", false);
        let me = from("Me", "me@example.org", true);
        assert!(!several_wrote(&[]));
        assert!(!several_wrote(&[
            ann.clone(),
            me.clone(),
            from("Ann", "Ann@example.org", false)
        ]));
        assert!(several_wrote(&[
            ann.clone(),
            me,
            from("Bo", "bo@example.org", false)
        ]));
        assert!(several_wrote(&[ann, from("Bo", "ann@example.org", false)]));
    }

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
