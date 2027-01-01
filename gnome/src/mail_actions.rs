//! What a conversation's and a message's menus offer beyond reading and
//! replying: tags, source, files, printing. And what a folder's menu does
//! with all of its mail.

use super::boards::ColumnSpec;
use super::compose::Draft;
use super::i18n::{Msg, because, msg, plain, t, tf};
use super::mcp::is_feeds;
use super::menus::{self, Item};
use super::reader::{Among, MailThread};
use super::{Load, Mailbox, Shown, Window, ask, label, str_of};
use adw::prelude::*;
use base64::Engine as _;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use webkit::prelude::WebViewExt;

/// A tag as the core keeps it: small letters, words joined.
pub fn tag_of(typed: &str) -> Option<String> {
    let tag = typed
        .trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    (!tag.is_empty()).then_some(tag)
}

/// What marks all of a folder read. A feed account is read as a whole there,
/// whatever the folder, so one of its folders goes by the conversation of all
/// its feeds.
fn reading(account: &str, folder: &Value) -> (&'static str, Value) {
    let name = str_of(folder, "name");
    if is_feeds(account) && folder["role"] == "folder" {
        let scope = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&name);
        let thread_id = format!("{account}#rss#all.{scope}");
        return (
            "rss.markRead",
            json!({ "thread_id": thread_id, "seen": true }),
        );
    }
    let params = json!({ "account_id": account, "folder_id": name });
    ("mail.markAllRead", params)
}

/// The tags on any of `messages`, each once.
pub fn tags_on(messages: &[Value]) -> Vec<String> {
    let mut tags = BTreeSet::new();
    for message in messages {
        for tag in message["tags"].as_array().into_iter().flatten() {
            // One with a $ is the mail system's own mark.
            tags.extend(
                tag.as_str()
                    .filter(|tag| !tag.starts_with('$'))
                    .map(str::to_string),
            );
        }
    }
    tags.into_iter().collect()
}

const QUOTE: Msg = msg("chat.actions.quoteInReply");

/// A conversation's action to answer one of its messages, by its ID, from the
/// box below.
pub const CHOOSE: &str = "reply.choose";

/// What a message's menu marks it as.
#[derive(Clone, Copy)]
enum Mark {
    Read(bool),
    Star(bool),
}

/// The core's name for one message of the conversation `ids`, wherever it is.
fn one_of(ids: &MailThread, message: &Value) -> Value {
    json!({
        "thread_id": ids.thread_id(),
        "folder": message["folder_id"],
        "message_ids": [message["id"]],
    })
}

/// What came encrypted isn't quoted, and what came from a file has no account
/// to answer from.
fn may_quote_from(message: &Value) -> bool {
    message["crypto"]["encrypted"] != true
        && !str_of(message, "account_id").is_empty()
        && !crate::reader::is_draft(message)
}

/// The link in `label` at a place in it. A label to select in only tells of
/// the one its cursor is in, so that goes there. What is selected stays.
pub fn link_at(label: &gtk::Label, (x, y): (f32, f32)) -> Option<String> {
    let (left, top) = label.layout_offsets();
    let layout = label.layout();
    let unit = gtk::pango::SCALE;
    let (inside, index, _) = layout.xy_to_index((x as i32 - left) * unit, (y as i32 - top) * unit);
    if !inside {
        return None;
    }
    let text = layout.text();
    let at = text.get(..index as usize)?.chars().count() as i32;
    let picked = label.selection_bounds();
    label.select_region(at, at);
    let link = label.current_uri();
    if let Some((start, end)) = picked {
        label.select_region(start, end);
    }
    link.map(|link| link.to_string())
}

/// The text selected in `label`.
fn picked_in(label: &gtk::Label) -> String {
    let Some((start, end)) = label.selection_bounds() else {
        return String::new();
    };
    let text = label.text();
    text.chars()
        .skip(start.max(0) as usize)
        .take((end - start).max(0) as usize)
        .collect()
}

/// Offer it in a plain text's own menu, for what is selected in it.
fn quote_from_label(label: &gtk::Label, quote: impl Fn(&str) + 'static) {
    let menu = gio::Menu::new();
    menu.append(Some(QUOTE.t()), Some("passage.quote"));
    label.set_extra_menu(Some(&menu));
    let action = gio::SimpleAction::new("quote", None);
    let from = label.downgrade();
    action.connect_activate(move |_, _| {
        let Some(label) = from.upgrade() else { return };
        let picked = picked_in(&label);
        quote(&picked);
    });
    let group = gio::SimpleActionGroup::new();
    group.add_action(&action);
    label.insert_action_group("passage", Some(&group));
    // Offered only while something is selected, looked at as the menu opens.
    let click = gtk::GestureClick::builder()
        .button(3)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let of = label.downgrade();
    click.connect_pressed(move |_, _, _, _| {
        if let Some(label) = of.upgrade() {
            action.set_enabled(label.selection_bounds().is_some());
        }
    });
    label.add_controller(click);
}

/// The same for a formatted message, in WebKit's menu.
fn quote_from_page(page: &webkit::WebView, quote: impl Fn(&str) + 'static) {
    let action = gio::SimpleAction::new("quote", None);
    let from = page.downgrade();
    let quote = Rc::new(quote);
    action.connect_activate(move |_, _| {
        let Some(page) = from.upgrade() else { return };
        let quote = quote.clone();
        page.evaluate_javascript(
            "String(window.getSelection())",
            None,
            None,
            None::<&gio::Cancellable>,
            move |picked| {
                if let Ok(picked) = picked {
                    quote(&picked.to_str());
                }
            },
        );
    });
    page.connect_context_menu(move |_, menu, hit| {
        if hit.context_is_selection() {
            menu.append(&webkit::ContextMenuItem::from_gaction(
                &action,
                QUOTE.t(),
                None,
            ));
        }
        // The reader's own look at it goes on after this.
        false
    });
}

/// How many tags a menu lists, unless a conversation has more of its own.
const MOST_TAGS: usize = 8;

/// The tags to list for a conversation with `had`: those, then the ones of
/// `known` used most.
fn tags_to_offer(had: &[String], known: &[Value]) -> Vec<String> {
    let mut others: Vec<(u64, String)> = known
        .iter()
        .map(|tag| (tag["count"].as_u64().unwrap_or(0), str_of(tag, "tag")))
        .filter(|(_, tag)| !had.contains(tag))
        .collect();
    others.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let room = MOST_TAGS.saturating_sub(had.len());
    let others = others.into_iter().take(room).map(|(_, tag)| tag);
    had.iter().cloned().chain(others).collect()
}

/// A tag as a small pill.
pub fn tag_pill(tag: &str) -> gtk::Label {
    let pill = label(tag, &["caption", "tag"]);
    pill.set_valign(gtk::Align::Center);
    pill
}

impl Window {
    /// What can be done with one message, beside its time.
    pub fn message_menu(self: &Rc<Self>, message: &Value, among: &Among) -> gtk::MenuButton {
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(t("chat.moreMessageActions"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular", "message-menu"])
            .build();
        let (w, message, among) = (Rc::downgrade(self), message.clone(), among.clone());
        menu.set_create_popup_func(move |button| {
            if let Some(w) = w.upgrade() {
                let menu = w.message_popover(&message, &among, button.upcast_ref());
                button.set_popover(Some(&menu));
            }
        });
        menu
    }

    /// `card`, a chat's bubble, with what is done most with its message in a
    /// pill over its top edge while the pointer is on it, as in Meron. `menu`,
    /// with the rest, comes last there.
    pub fn with_actions(
        self: &Rc<Self>,
        message: &Value,
        among: &Among,
        card: &gtk::Box,
        menu: &gtk::MenuButton,
    ) -> gtk::Overlay {
        // How far the pill is above the bubble, clear of the time in it, and
        // from its end.
        const ABOVE: i32 = 20;
        const FROM_END: i32 = 8;
        let pill = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        pill.add_css_class("bubble-actions");
        // The core says which can be reacted to.
        if message["can_react"] == true {
            let react = gtk::MenuButton::builder()
                .icon_name("meron-react-symbolic")
                .tooltip_text(t("chat.actions.react"))
                .css_classes(["flat", "circular", "message-menu"])
                .build();
            let (w, of) = (Rc::downgrade(self), message.clone());
            react.set_create_popup_func(move |button| {
                if let Some(w) = w.upgrade() {
                    let popover = gtk::Popover::new();
                    popover.set_child(Some(&w.reaction_picker(&of, &popover)));
                    button.set_popover(Some(&popover));
                }
            });
            pill.append(&react);
        }
        let open = if let Some(edit) = among.edit.clone() {
            Some((t("chat.actions.openDraft"), edit))
        } else if among.ids.is_some() {
            let (w, of) = (Rc::downgrade(self), message.clone());
            let open = move || {
                if let Some(w) = w.upgrade() {
                    w.open_message_tab(&of);
                }
            };
            Some((
                t("threads.actions.openInNewTab"),
                Rc::new(open) as Rc<dyn Fn()>,
            ))
        } else {
            None
        };
        if let Some((text, run)) = open {
            let open = gtk::Button::builder()
                .icon_name("meron-open-symbolic")
                .tooltip_text(text)
                .css_classes(["flat", "circular", "message-menu"])
                .build();
            open.connect_clicked(move |_| run());
            pill.append(&open);
        }
        menu.set_icon_name("view-more-horizontal-symbolic");
        pill.append(menu);

        let over = gtk::Overlay::builder().child(card).build();
        over.add_overlay(&pill);

        // On screen while the pointer is on the bubble, the focus is in the
        // pill, or a menu of its own is open. Else it takes no clicks either:
        // it reaches over the message above.
        pill.set_can_target(false);
        let pointing = gtk::EventControllerMotion::new();
        let focus = gtk::EventControllerFocus::new();
        let mut menus = Vec::new();
        let mut button = pill.first_child();
        while let Some(this) = button {
            button = this.next_sibling();
            // Clicked, one would keep the focus, and the pill on screen.
            this.set_focus_on_click(false);
            menus.extend(this.downcast::<gtk::MenuButton>());
        }
        let show = {
            let (pill, pointing, focus) =
                (pill.downgrade(), pointing.downgrade(), focus.downgrade());
            let menus: Vec<_> = menus.iter().map(|menu| menu.downgrade()).collect();
            Rc::new(move || {
                let Some(pill) = pill.upgrade() else { return };
                let shown = pointing.upgrade().is_some_and(|on| on.contains_pointer())
                    || focus.upgrade().is_some_and(|on| on.contains_focus())
                    || menus
                        .iter()
                        .any(|menu| menu.upgrade().is_some_and(|menu| menu.is_active()));
                pill.set_can_target(shown);
                if shown {
                    pill.add_css_class("shown");
                } else {
                    pill.remove_css_class("shown");
                }
            })
        };
        for menu in &menus {
            let show = show.clone();
            menu.connect_active_notify(move |_| show());
        }
        let shows = show.clone();
        pointing.connect_contains_pointer_notify(move |_| shows());
        focus.connect_contains_focus_notify(move |_| show());
        over.add_controller(pointing);
        pill.add_controller(focus);

        over.connect_get_child_position(|over, pill| {
            let width = pill.measure(gtk::Orientation::Horizontal, -1).1;
            let height = pill.measure(gtk::Orientation::Vertical, width).1;
            let x = match over.direction() {
                gtk::TextDirection::Rtl => FROM_END,
                _ => over.width() - width - FROM_END,
            };
            Some(gtk::gdk::Rectangle::new(x, -ABOVE, width, height))
        });
        over
    }

    /// The menu of a message, asked for from `at` in its card.
    fn message_popover(
        self: &Rc<Self>,
        message: &Value,
        among: &Among,
        at: &gtk::Widget,
    ) -> gtk::Popover {
        // Read or starred since it was drawn, which draws nothing again.
        let message = among.now(message);
        let menu = menus::popover(&self.message_items(&message, among, at));
        // The core says which can be reacted to.
        if message["can_react"] == true {
            let picker = self.reaction_picker(&message, &menu);
            picker.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            menus::put_above(&menu, &picker);
        }
        menu
    }

    /// What the menu of a message holds, in groups, as in Meron.
    fn message_items(
        self: &Rc<Self>,
        message: &Value,
        among: &Among,
        at: &gtk::Widget,
    ) -> menus::Groups {
        let item = |icon, text: &str, run: fn(&Rc<Window>, &Value)| {
            let (w, message) = (Rc::downgrade(self), message.clone());
            Item::new(icon, text, move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &message);
                }
            })
        };
        let marked = |icon, text: &str, change: Mark| {
            let (w, message, among) = (Rc::downgrade(self), message.clone(), among.clone());
            Item::new(icon, text, move || {
                if let Some(w) = w.upgrade() {
                    w.mark_message(&message, &among, change);
                }
            })
        };
        let draft = crate::reader::is_draft(message);
        // One read from a file is in no account to answer from.
        let kept = !str_of(message, "account_id").is_empty();
        let whole = message["body_missing"] != true;
        // On the server, or in local folders: not one still being sent.
        let stored = crate::message_window::raw_of(message).is_some();

        let mut open = Vec::new();
        if let Some(edit) = among.edit.clone() {
            let text = t("chat.actions.openDraft");
            open.push(Item::new("document-edit-symbolic", text, move || edit()));
        } else if among.ids.is_some() {
            open.push(item(
                "window-new-symbolic",
                t("threads.actions.openInNewWindow"),
                Window::open_message,
            ));
        }
        if let Some(thread) = among.open.clone() {
            let text = t("people.openThread");
            open.insert(0, Item::new("tab-new-symbolic", text, move || thread()));
        }

        let mut marks = Vec::new();
        if stored && among.ids.is_some() {
            marks.push(if message["unread"] == true {
                let text = t("threads.actions.markAsRead");
                marked("meron-mail-read-symbolic", text, Mark::Read(true))
            } else {
                let text = t("threads.actions.markAsUnread");
                marked("mail-unread-symbolic", text, Mark::Read(false))
            });
            marks.push(if message["starred"] == true {
                marked("starred-symbolic", t("chat.unstar"), Mark::Star(false))
            } else {
                marked("meron-star-symbolic", t("chat.star"), Mark::Star(true))
            });
        }

        let mut answers = Vec::new();
        if kept && !draft {
            // From the box below its conversation, where it is in one.
            let (w, at, answered) = (Rc::downgrade(self), at.downgrade(), message.clone());
            answers.push(Item::new(
                "mail-reply-sender-symbolic",
                t("chat.actions.reply"),
                move || {
                    let known = !str_of(&answered, "message_id").is_empty();
                    let chosen = at.upgrade().filter(|_| known).is_some_and(|at| {
                        let id = str_of(&answered, "id").to_variant();
                        at.activate_action(CHOOSE, Some(&id)).is_ok()
                    });
                    if let Some(w) = w.upgrade().filter(|_| !chosen) {
                        w.answer_one(&answered, Draft::reply, "");
                    }
                },
            ));
            if !super::compose::reply_all_extras(std::slice::from_ref(message)).is_empty() {
                answers.push(item(
                    "mail-reply-all-symbolic",
                    t("chat.actions.replyAll"),
                    Window::reply_all_to,
                ));
            }
            answers.push(item(
                "mail-forward-symbolic",
                t("chat.actions.forward"),
                Window::forward_one,
            ));
            if whole {
                answers.push(item(
                    "document-edit-symbolic",
                    t("chat.actions.editAsNewMessage"),
                    Window::edit_as_new,
                ));
            }
        }

        let mut text = Vec::new();
        if let Some(translate) = self.translate_choice(message) {
            text.push(Item::new(
                "preferences-desktop-locale-symbolic",
                t("chat.actions.translate"),
                move || translate(),
            ));
        }
        if whole && !str_of(message, "body").trim().is_empty() {
            text.push(item(
                "edit-copy-symbolic",
                t("chat.copyMessageText"),
                |w, message| {
                    let text = str_of(message, "body");
                    gtk::prelude::WidgetExt::display(&w.window)
                        .clipboard()
                        .set_text(text.trim());
                    w.say(t("common.copied"));
                },
            ));
        }
        if stored && self.core.offers("messages.saveRaw") {
            text.push(item(
                "document-save-symbolic",
                t("chat.actions.saveAsEml"),
                Window::save_message,
            ));
            text.push(item(
                "text-x-generic-symbolic",
                t("chat.actions.showOriginal"),
                Window::view_source,
            ));
        }
        text.push(item(
            "document-print-symbolic",
            t("chat.actions.print"),
            Window::print_message,
        ));

        let mut gone = Vec::new();
        if stored && among.ids.is_some() {
            let name = if draft {
                t("chat.actions.discardDraft")
            } else {
                t("chat.actions.deleteMessage")
            };
            let (w, message, among) = (Rc::downgrade(self), message.clone(), among.clone());
            let delete = Item::new("user-trash-symbolic", name, move || {
                if let Some(w) = w.upgrade() {
                    w.delete_message(&message, &among);
                }
            });
            gone.push(delete.danger());
        }
        vec![open, marks, answers, text, gone]
    }

    /// Offer the menu of a message where its card is right-clicked, or held on
    /// a touch screen. On a link or on text picked, it is of those instead.
    /// `page` is its web view, whose own menu stays for what is in it.
    pub fn offer_message_menu(
        self: &Rc<Self>,
        message: &Value,
        among: &Among,
        card: &gtk::Box,
        page: Option<&webkit::WebView>,
    ) {
        // Ahead of the text, which has a menu of its own.
        let click = gtk::GestureClick::builder()
            .button(3)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        // Where it was pressed last, which WebKit doesn't say.
        let pressed = Rc::new(Cell::new((0.0, 0.0)));
        let (w, of, all, at) = (
            Rc::downgrade(self),
            message.clone(),
            among.clone(),
            pressed.clone(),
        );
        click.connect_pressed(move |click, _, x, y| {
            let (Some(w), Some(card)) = (w.upgrade(), click.widget()) else {
                return;
            };
            at.set((x, y));
            let on = card.pick(x, y, gtk::PickFlags::DEFAULT);
            if on.as_ref().is_some_and(|on| on.is::<webkit::WebView>()) {
                return;
            }
            click.set_state(gtk::EventSequenceState::Claimed);
            let menu = on
                .and_downcast::<gtk::Label>()
                .and_then(|text| {
                    let at = gtk::graphene::Point::new(x as f32, y as f32);
                    let at = card.compute_point(&text, &at)?;
                    w.passage_menu(&of, &text, (at.x(), at.y()))
                })
                .unwrap_or_else(|| w.message_popover(&of, &all, &card));
            menus::show_in(&menu, &card, (x, y));
        });
        card.add_controller(click);
        let press = gtk::GestureLongPress::builder().touch_only(true).build();
        let (w, of, all) = (Rc::downgrade(self), message.clone(), among.clone());
        press.connect_pressed(move |press, x, y| {
            if let (Some(w), Some(card)) = (w.upgrade(), press.widget()) {
                press.set_state(gtk::EventSequenceState::Claimed);
                menus::show_in(&w.message_popover(&of, &all, &card), &card, (x, y));
            }
        });
        card.add_controller(press);
        let Some(page) = page else { return };
        let (w, of, all) = (Rc::downgrade(self), message.clone(), among.clone());
        let card = card.downgrade();
        page.connect_context_menu(move |_, menu, hit| {
            if hit.context_is_selection() || hit.context_is_link() || hit.context_is_image() {
                // Nothing left to offer: no empty menu.
                return menu.n_items() == 0;
            }
            let (Some(w), Some(card)) = (w.upgrade(), card.upgrade()) else {
                return true;
            };
            let menu = w.message_popover(&of, &all, card.upcast_ref());
            menus::show_in(&menu, card.upcast_ref(), pressed.get());
            true
        });
    }

    /// The menu of the link under the pointer in `text`, or of what is picked
    /// in it. None where there is neither.
    fn passage_menu(
        self: &Rc<Self>,
        message: &Value,
        text: &gtk::Label,
        at: (f32, f32),
    ) -> Option<gtk::Popover> {
        let mut groups = Vec::new();
        if let Some(link) = link_at(text, at) {
            let (w, url) = (Rc::downgrade(self), link.clone());
            let open = Item::new(
                "window-new-symbolic",
                t("chat.actions.openLink"),
                move || {
                    if let Some(w) = w.upgrade() {
                        super::open_uri(&w.front_window(), &url);
                    }
                },
            );
            let clipboard = text.clipboard();
            let copy = Item::new(
                "edit-copy-symbolic",
                t("chat.actions.copyLinkAddress"),
                move || clipboard.set_text(&link),
            );
            groups.push(vec![open, copy]);
        }
        let picked = picked_in(text);
        if !picked.trim().is_empty() {
            let (clipboard, passage) = (text.clipboard(), picked.clone());
            let mut group = vec![Item::new(
                "edit-copy-symbolic",
                t("common.copy"),
                move || clipboard.set_text(&passage),
            )];
            if may_quote_from(message) {
                let (w, of, from) = (Rc::downgrade(self), message.clone(), text.downgrade());
                group.push(Item::new(
                    "mail-reply-sender-symbolic",
                    QUOTE.t(),
                    move || {
                        if let (Some(w), Some(from)) = (w.upgrade(), from.upgrade()) {
                            w.quote_in_reply(&of, &picked, from.upcast_ref());
                        }
                    },
                ));
            }
            groups.push(group);
        }
        (!groups.is_empty()).then(|| menus::popover(&groups))
    }

    /// Mark one message of a conversation, and leave the others.
    fn mark_message(self: &Rc<Self>, message: &Value, among: &Among, mark: Mark) {
        let Some(ids) = &among.ids else { return };
        let mut params = one_of(ids, message);
        let method = match mark {
            Mark::Read(seen) => {
                params["seen"] = json!(seen);
                "mail.markRead"
            }
            Mark::Star(starred) => {
                params["starred"] = json!(starred);
                "mail.markStarred"
            }
        };
        among.note(message, |message| match mark {
            Mark::Read(seen) => {
                message["unread"] = json!(!seen);
                message["seen"] = json!(seen);
            }
            Mark::Star(starred) => message["starred"] = json!(starred),
        });
        if let (Some(read), Mark::Read(true)) = (&among.read, mark) {
            return read(message);
        }
        let (w, account) = (self.clone(), ids.account.clone());
        glib::spawn_future_local(async move {
            if let Err(err) = w.core.call(method, params).await {
                w.say(&because(t("mobile.status.messageUpdateFailed"), &err));
            }
            // As it is in the store, whichever way it went.
            w.conversations_changed(&json!({ "account": account }));
            w.reload_quiet();
        });
    }

    /// Move one message of a conversation to Trash, or delete it for good
    /// where it is there already. A draft is discarded.
    fn delete_message(self: &Rc<Self>, message: &Value, among: &Among) {
        let Some(ids) = among.ids.clone() else { return };
        let (w, message, among) = (self.clone(), message.clone(), among.clone());
        glib::spawn_future_local(async move {
            // None once the conversation is no longer shown where this began.
            let others = || {
                among.messages.upgrade().map(|messages| {
                    let messages = messages.borrow();
                    messages.iter().any(|one| {
                        one["id"] != message["id"] && !w.board.marks.is_removing(&str_of(one, "id"))
                    })
                })
            };
            let had_others = others().unwrap_or(true);
            let draft = crate::reader::is_draft(&message);
            let forever = draft || ids.account == "local" || message["folder_role"] == "trash";
            let (title, action) = if draft {
                (
                    t("mobile.compose.discardDraftTitle"),
                    t("chat.actions.discardDraft"),
                )
            } else if forever {
                (
                    t("chat.actions.deleteMessage"),
                    t("threads.actions.deleteForever"),
                )
            } else {
                (
                    t("chat.actions.deleteMessage"),
                    t("threads.actions.moveToTrash"),
                )
            };
            let body = if forever {
                t("mobile.compose.discardDraftText")
            } else {
                ""
            };
            if !ask::confirm(&w.front(), title, body, action, true).await {
                return;
            }
            let (id, thread_id) = (str_of(&message, "id"), ids.thread_id());
            if w.board.marks.is_removing(&id) || w.board.marks.is_leaving(&thread_id) {
                return;
            }
            // The last of its conversation takes that with it. One shown among
            // those of other threads doesn't tell.
            let last = among.open.is_none() && !others().unwrap_or(had_others);
            let place = json!({
                "id": id,
                "thread_id": thread_id,
                "account_id": ids.account,
                "folder_id": ids.folder,
            });
            // Gone at once, and back if the server refuses.
            let reveal = |shown: bool| {
                if let Some(reveal) = &among.reveal {
                    reveal(&id, shown);
                }
            };
            let changed = || w.conversations_changed(&json!({ "account": ids.account }));
            let ticket = if last {
                w.close_leaving(std::slice::from_ref(&thread_id), None);
                let row = w.listed_as(&thread_id).unwrap_or(place);
                w.show_leaving(&[row])[0]
            } else {
                let ticket = w.board.marks.begin_removing(&place);
                reveal(false);
                changed();
                ticket
            };
            w.mark_turn(ticket).await;
            let result = match w.core.call("mail.delete", one_of(&ids, &message)).await {
                Ok(result) => match super::triage::nothing_done(&result) {
                    None => Ok(result),
                    Some(why) => Err(why.to_string()),
                },
                Err(err) => Err(plain(&err)),
            };
            let took = result.is_ok();
            w.board.marks.end(ticket, took);
            match result {
                Ok(result) => {
                    let trashed = !str_of(&result, "trash").is_empty();
                    w.say(if trashed && result["permanent"] != true {
                        t("mail.toast.messageMovedToTrash")
                    } else if draft {
                        t("mail.toast.draftDiscarded")
                    } else {
                        t("chat.messageDeleted")
                    });
                }
                Err(why) => {
                    if last {
                        w.put_back(std::slice::from_ref(&thread_id));
                    } else {
                        reveal(true);
                    }
                    w.say(&why);
                }
            }
            changed();
            if among.open.is_some() {
                w.close_if_empty(&ids).await;
            }
            if took {
                w.search_is_stale(false);
            }
            w.marks_ended(&[]);
        });
    }

    /// Close the tabs of a conversation if no message of it is left.
    async fn close_if_empty(&self, ids: &MailThread) {
        let read = self.core.call("messages.thread", ids.params()).await;
        let gone = |page: &Value| page["messages"].as_array().is_some_and(Vec::is_empty);
        if read.is_ok_and(|page| gone(&page)) {
            self.close_tabs(|open| MailThread::parse(open).is_some_and(|open| open.is_same(ids)));
        }
    }

    fn reply_all_to(self: &Rc<Self>, message: &Value) {
        self.answer_one(message, Draft::reply_all, "");
    }

    fn forward_one(self: &Rc<Self>, message: &Value) {
        self.forward(
            &str_of(message, "account_id"),
            std::slice::from_ref(message),
            &str_of(message, "subject"),
        );
    }

    /// Offer "Quote in Reply" for text picked in a message shown in `body`.
    pub fn offer_quoting(self: &Rc<Self>, message: &Value, body: &gtk::Widget) {
        if !may_quote_from(message) {
            return;
        }
        let mut look = vec![body.clone()];
        while let Some(widget) = look.pop() {
            let quote = {
                let (w, message) = (Rc::downgrade(self), message.clone());
                let from = widget.downgrade();
                move |passage: &str| {
                    if let (Some(w), Some(from)) = (w.upgrade(), from.upgrade()) {
                        w.quote_in_reply(&message, passage, &from);
                    }
                }
            };
            if let Some(page) = widget.downcast_ref::<webkit::WebView>() {
                quote_from_page(page, quote);
                continue;
            }
            match widget.downcast_ref::<gtk::Label>() {
                Some(label) if label.is_selectable() => quote_from_label(label, quote),
                _ => {}
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                look.push(next);
            }
        }
    }

    /// Put a passage of `message` in the reply below its conversation, or in
    /// a new one where there is no box for it.
    fn quote_in_reply(self: &Rc<Self>, message: &Value, passage: &str, from: &gtk::Widget) {
        let quoted = super::compose::passage_quote(passage);
        if quoted.is_empty() {
            return self.say(t("chat.selectQuote"));
        }
        let below = self
            .conversation_in_front()
            .filter(|page| from.is_ancestor(page))
            .and_then(|page| crate::hotkeys::named(&page, crate::hotkeys::QUICK_REPLY))
            .and_downcast::<gtk::TextView>()
            .filter(|text| text.is_mapped() && text.is_sensitive() && text.is_editable());
        let Some(text) = below else {
            let make = match self.prefs.replies_to_all() {
                true => Draft::reply_all,
                false => Draft::reply,
            };
            return self.answer_one(message, make, &quoted);
        };
        let buffer = text.buffer();
        let written = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let written = written.trim_end();
        let between = if written.is_empty() { "" } else { "\n\n" };
        // What is there already stays as it is, to be undone to.
        let mut end = buffer.end_iter();
        let mut start = buffer.iter_at_offset(written.chars().count() as i32);
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut buffer.end_iter(), &format!("{between}{quoted}\n\n"));
        buffer.end_user_action();
        buffer.place_cursor(&buffer.end_iter());
        text.grab_focus();
        text.scroll_mark_onscreen(&buffer.get_insert());
    }

    /// Answer one message, from the address it came to, with `begun` written
    /// already.
    fn answer_one(
        self: &Rc<Self>,
        message: &Value,
        make: fn(&str, &[Value], &str) -> Draft,
        begun: &str,
    ) {
        let account = str_of(message, "account_id");
        let messages = std::slice::from_ref(message);
        let mut draft = make(&account, messages, &str_of(message, "subject"));
        draft.from = self
            .accounts
            .borrow()
            .iter()
            .find(|known| str_of(known, "id") == account)
            .map(|known| super::compose::answering_alias(known, messages))
            .unwrap_or_default();
        if !begun.is_empty() {
            // The passage stands for the whole.
            draft.body = format!("{begun}\n\n");
        } else if draft.answers && self.prefs.quotes() {
            draft.quote = super::compose::reply_quote(messages);
        }
        self.compose(draft);
    }

    /// The conversation's tags, each a click away from the others that have
    /// it, and changed from its menu.
    pub fn tag_line(self: &Rc<Self>, account: &str, tags: Vec<String>) -> TagLine {
        let line = TagLine {
            account: account.to_string(),
            tags: Rc::new(RefCell::new(tags)),
            shown: gtk::Box::new(gtk::Orientation::Horizontal, 4),
        };
        line.draw(self);
        line
    }

    /// A page of a conversation's menu: `tags`, those it has, and the ones
    /// used most, each a click to put on or take off, and a way to more.
    pub fn tag_page(
        self: &Rc<Self>,
        menu: &gtk::Popover,
        ids: &MailThread,
        tags: &Rc<RefCell<Vec<String>>>,
    ) -> gtk::Box {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let (w, ids, tags) = (Rc::downgrade(self), ids.clone(), tags.clone());
        let fill = {
            let (page, menu) = (page.downgrade(), menu.downgrade());
            move |known: &[Value]| {
                let (Some(page), Some(menu)) = (page.upgrade(), menu.upgrade()) else {
                    return;
                };
                let had = tags.borrow().clone();
                let rows = tags_to_offer(&had, known)
                    .into_iter()
                    .map(|tag| {
                        let on = had.contains(&tag);
                        let (w, ids, tags) = (w.clone(), ids.clone(), tags.clone());
                        let name = tag.clone();
                        Item::turn("meron-tag-symbolic", &name, on, move |on| {
                            if let Some(w) = w.upgrade() {
                                w.turn_tag(&ids, &tag, on, &tags);
                            }
                        })
                    })
                    .collect();
                let (w, ids, tags) = (w.clone(), ids.clone(), tags.clone());
                let other = Item::new("list-add-symbolic", t("tags.placeholder"), move || {
                    if let Some(w) = w.upgrade() {
                        w.edit_tags(&ids, &w.tag_line(&ids.account, tags.borrow().clone()));
                    }
                });
                menus::fill(&page, &menu, &vec![rows, vec![other]]);
            }
        };
        fill(&[]);
        let w = self.clone();
        glib::spawn_future_local(async move {
            match w.core.call("mail.tagList", json!({})).await {
                Ok(known) => fill(known["tags"].as_array().map_or(&[], Vec::as_slice)),
                Err(err) => w.say(&plain(&err)),
            }
        });
        page
    }

    /// Put `tag` on a conversation that has `tags`, or take it off.
    fn turn_tag(
        self: &Rc<Self>,
        ids: &MailThread,
        tag: &str,
        on: bool,
        tags: &Rc<RefCell<Vec<String>>>,
    ) {
        let (add, remove) = if on {
            (vec![tag], vec![])
        } else {
            (vec![], vec![tag])
        };
        let params = json!({
            "thread_id": ids.thread_id(),
            "folder": ids.folder,
            "add": add,
            "remove": remove,
        });
        let (w, tags) = (self.clone(), tags.clone());
        let account = ids.account.clone();
        glib::spawn_future_local(async move {
            match w.core.call("mail.setTags", params).await {
                Ok(result) => {
                    let now = result["tags"].as_array().into_iter().flatten();
                    let now = now.filter_map(|tag| tag.as_str().map(str::to_string));
                    tags.replace(now.collect());
                    // One open shows them too.
                    w.conversations_changed(&json!({ "account": account }));
                }
                Err(err) => w.say(&plain(&err)),
            }
            w.reload_quiet();
        });
    }

    // feature: mail.tags
    /// Choose a conversation's tags, among those in use or new ones.
    pub fn edit_tags(self: &Rc<Self>, ids: &MailThread, line: &TagLine) {
        let (w, ids, line) = (self.clone(), ids.clone(), line.clone());
        glib::spawn_future_local(async move {
            let known = match w.core.call("mail.tagList", json!({})).await {
                Ok(known) => known,
                Err(err) => return w.say(&plain(&err)),
            };
            let had: BTreeSet<String> = line.tags.borrow().iter().cloned().collect();
            let mut names = had.clone();
            for tag in known["tags"].as_array().into_iter().flatten() {
                names.insert(str_of(tag, "tag"));
            }
            let chosen = Rc::new(RefCell::new(had.clone()));
            let had = Rc::new(RefCell::new(had));
            // One renamed or deleted from its menu is so here at once, saved
            // or not: under its old name, saving would bring it back.
            let rows: Rc<RefCell<Vec<TagRow>>> = Rc::default();
            let replaced: Replaced = {
                let (w, line) = (Rc::downgrade(&w), line.clone());
                let rows = rows.clone();
                let (chosen, had) = (chosen.clone(), had.clone());
                Rc::new(move |tag, to| {
                    for tags in [&chosen, &had] {
                        let mut tags = tags.borrow_mut();
                        if tags.remove(tag) {
                            tags.extend(to.map(str::to_string));
                        }
                    }
                    // Renamed to one that is listed: its switch says so.
                    let other = rows
                        .borrow()
                        .iter()
                        .find(|(name, _)| Some(name.as_str()) == to)
                        .and_then(|(_, row)| row.upgrade());
                    if let (Some(row), Some(to)) = (other, to) {
                        let on = chosen.borrow().contains(to);
                        row.set_active(on);
                    }
                    let tags = with_replaced(&line.tags.borrow(), tag, to);
                    line.tags.replace(tags);
                    if let Some(w) = w.upgrade() {
                        line.draw(&w);
                    }
                })
            };
            let new = adw::EntryRow::builder()
                .title(t("tags.placeholder"))
                .build();
            let group = adw::PreferencesGroup::new();
            group.add(&new);
            for tag in names {
                let row = adw::SwitchRow::builder()
                    .title(&tag)
                    .use_markup(false)
                    .active(had.borrow().contains(&tag))
                    .build();
                row.add_prefix(&w.tag_menu(&tag, &row, &replaced));
                rows.borrow_mut().push((tag.clone(), row.downgrade()));
                let (chosen, tag) = (chosen.clone(), tag);
                row.connect_active_notify(move |row| {
                    if row.is_active() {
                        chosen.borrow_mut().insert(tag.clone());
                    } else {
                        chosen.borrow_mut().remove(&tag);
                    }
                });
                group.add(&row);
            }
            let (sender, typed) = (w.clone(), new.clone());
            let send = move || {
                let had = had.borrow();
                let mut wanted = chosen.borrow().clone();
                wanted.extend(typed.text().split(',').filter_map(tag_of));
                let add: Vec<&String> = wanted.difference(&had).collect();
                let remove: Vec<&String> = had.difference(&wanted).collect();
                let params = json!({
                    "thread_id": ids.thread_id(),
                    "folder": ids.folder,
                    "add": add,
                    "remove": remove,
                });
                let (w, line) = (sender.clone(), line.clone());
                async move {
                    let result = w.core.call("mail.setTags", params).await?;
                    let tags = result["tags"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|tag| tag.as_str().map(str::to_string))
                        .collect();
                    line.tags.replace(tags);
                    line.draw(&w);
                    w.reload_quiet();
                    Ok(())
                }
            };
            let (dialog, done) =
                crate::feeds::form(t("tags.title"), t("buttons.save"), &[&group], send);
            // The button keeps the entry, which mustn't keep the button.
            let done = done.downgrade();
            new.connect_entry_activated(move |_| {
                if let Some(done) = done.upgrade() {
                    done.emit_clicked();
                }
            });
            dialog.present(Some(&w.front()));
            new.grab_focus();
        });
    }

    /// Rename or delete a tag wherever it is.
    fn tag_menu(
        self: &Rc<Self>,
        tag: &str,
        row: &adw::SwitchRow,
        replaced: &Replaced,
    ) -> gtk::MenuButton {
        let change = |delete: bool| -> Rc<dyn Fn()> {
            let (w, tag, row) = (Rc::downgrade(self), tag.to_string(), row.downgrade());
            let replaced = replaced.clone();
            Rc::new(move || {
                let Some(w) = w.upgrade() else { return };
                let (tag, row, replaced) = (tag.clone(), row.clone(), replaced.clone());
                glib::spawn_future_local(async move {
                    let to = if delete {
                        let title = t("tags.manage.delete").to_string();
                        let body = t("tags.deleteHint");
                        if !ask::confirm(&w.front(), &title, body, t("buttons.delete"), true).await
                        {
                            return;
                        }
                        None
                    } else {
                        let title = t("tags.manage.rename").to_string();
                        let typed = ask::text(
                            &w.front(),
                            &title,
                            "",
                            t("contacts.editorName"),
                            &tag,
                            t("folders.rename.confirmButton"),
                        )
                        .await;
                        match typed.as_deref().and_then(tag_of) {
                            Some(to) if to != tag => Some(to),
                            _ => return,
                        }
                    };
                    // Boards are kept here, so their searches follow here too.
                    let queries = w.saved_searches();
                    let params = json!({ "tag": tag, "to": to, "queries": queries });
                    match w.core.call("mail.replaceTag", params).await {
                        Ok(result) => {
                            w.follow_searches(&queries, &result["queries"]);
                            // The core has changed those of smart folders.
                            w.reread_views();
                        }
                        Err(err) => {
                            return w.say_in_front(&because(
                                t("mobile.status.messageUpdateFailed"),
                                &err,
                            ));
                        }
                    }
                    replaced(&tag, to.as_deref());
                    // Saved for every message already: the dialog has
                    // nothing left to say about this one.
                    if let Some(row) = row.upgrade() {
                        row.set_sensitive(false);
                        row.set_subtitle(&match &to {
                            Some(to) => tf("folders.rename.done", &[("folder", &to)]),
                            None => tf("settings.signature.deleted", &[("name", &tag)]),
                        });
                    }
                    w.reload_quiet();
                });
            })
        };
        ask::menu(
            "view-more-symbolic",
            t("common.more"),
            vec![
                (
                    "document-edit-symbolic",
                    t("folders.rename.confirmButton"),
                    change(false),
                ),
                ("user-trash-symbolic", t("buttons.delete"), change(true)),
            ],
        )
    }

    // feature: mail.empty-folder
    /// Delete everything in Trash or Junk.
    pub fn empty_folder(self: &Rc<Self>, account: &str, folder: &Value) {
        let (w, account, folder) = (self.clone(), account.to_string(), folder.clone());
        glib::spawn_future_local(async move {
            let name = match str_of(&folder, "display_name") {
                name if name.is_empty() => str_of(&folder, "name"),
                name => name,
            };
            let title = tf("threads.emptyFolder.confirmTitle", &[("folder", &name)]);
            let body = tf("threads.emptyFolder.confirmMessage", &[("folder", &name)]);
            if !ask::confirm(
                &w.window,
                &title,
                &body,
                t("threads.emptyFolder.confirmButton"),
                true,
            )
            .await
            {
                return;
            }
            let params = json!({ "account_id": account, "folder_id": folder["name"] });
            match w.core.call("mail.emptyFolder", params).await {
                Ok(_) => w.say(&tf("threads.emptyFolder.done", &[("folder", &name)])),
                Err(err) => w.say(&because(
                    &tf("threads.emptyFolder.failed", &[("folder", &name)]),
                    &err,
                )),
            }
            w.clone().reload_quiet();
            w.reload_folders();
        });
    }

    pub fn read_folder(self: &Rc<Self>, account: &str, folder: &Value) {
        let (method, params) = reading(account, folder);
        let spec = ColumnSpec::new(account, &super::marks::folder_id(folder));
        self.mark_folders_read(vec![(spec, method, params)], Vec::new(), false);
    }

    /// Whether new mail in a folder is told, as its inbox's always is.
    pub fn notify_of_folder(self: &Rc<Self>, account: &str, folder: &Value, on: bool) {
        let name = match str_of(folder, "display_name") {
            name if name.is_empty() => str_of(folder, "name"),
            name => name,
        };
        let params = json!({ "account_id": account, "folder_id": folder["name"], "enabled": on });
        let w = self.clone();
        glib::spawn_future_local(async move {
            match w.core.call("mail.folderSetNotify", params).await {
                Ok(_) if on => w.say(&tf("folders.notify.enabled", &[("folder", &name)])),
                Ok(_) => w.say(&tf("folders.notify.disabled", &[("folder", &name)])),
                Err(err) => w.say(&plain(&err)),
            }
            w.reload_folders();
        });
    }

    /// The starred conversations and posts, as a page of threads: the latest,
    /// or the latest of `account`. The core gives every account's together, so
    /// for one it is read on until enough of them are its own. `params` has
    /// how many, where to start, the search and the list's filter.
    pub async fn starred(&self, mut params: Value, account: Option<&str>) -> Result<Value, String> {
        let wanted = params["limit"].as_u64().unwrap_or_default() as usize;
        let mut threads: Vec<Value> = Vec::new();
        loop {
            let page = self.core.call("mail.starredItems", params.clone()).await?;
            let items = page["items"].as_array().into_iter().flatten();
            threads.extend(
                items
                    .filter(|item| account.is_none_or(|id| str_of(item, "account_id") == id))
                    .cloned(),
            );
            let next = str_of(&page, "next_cursor");
            if threads.len() >= wanted
                || next.is_empty()
                || params["before_cursor"] == next.as_str()
            {
                return Ok(json!({ "threads": threads, "next_cursor": next }));
            }
            params["before_cursor"] = json!(next);
        }
    }

    /// Search every folder for a tag on a conversation of `account`.
    fn show_tag(self: &Rc<Self>, tag: &str, account: &str) {
        self.show_board(false);
        // The mailbox shown may have changed under its tab since.
        // A smart folder would only be searched for what it has itself.
        let elsewhere = match &*self.mailbox.borrow() {
            Mailbox::Account { id, .. } => id != account,
            Mailbox::View { .. } => true,
            // Which may be left out of the unified list.
            Mailbox::Unified => self
                .account(account)
                .is_some_and(|account| account["included_in_unified"] == false),
        };
        if elsewhere {
            let name = {
                let accounts = self.accounts.borrow();
                let own = accounts.iter().find(|one| str_of(one, "id") == account);
                own.map(crate::account_name)
            };
            self.mailbox.replace(match name {
                Some(name) => Mailbox::Account {
                    id: account.to_string(),
                    name,
                    feeds: is_feeds(account),
                },
                None => Mailbox::Unified,
            });
            self.account_folders.replace(None);
            self.render_folders();
            self.select_shown_mailbox();
        }
        self.folder.replace(Shown::Role(&super::FOLDERS[0]));
        self.search_everywhere.set_active(true);
        self.search.set_text(&format!("tag:{tag}"));
        self.inner.set_show_content(false);
        self.come_forward();
        // The search may be the one there was, which says nothing new.
        self.clone().load_threads(Load::Show);
    }
}

/// A tag's name, and its switch in the dialog.
type TagRow = (String, glib::WeakRef<adw::SwitchRow>);

/// Told a tag's name, and its new one unless it was deleted.
type Replaced = Rc<dyn Fn(&str, Option<&str>)>;

/// `tags` with `tag` called `to`, or gone, and none twice.
fn with_replaced(tags: &[String], tag: &str, to: Option<&str>) -> Vec<String> {
    let mut now: Vec<String> = Vec::new();
    for known in tags {
        let name = if known == tag {
            to
        } else {
            Some(known.as_str())
        };
        if let Some(name) = name.filter(|name| !now.iter().any(|one| one == name)) {
            now.push(name.to_string());
        }
    }
    now
}

/// The pills of a conversation's tags, drawn again as they change.
#[derive(Clone)]
pub struct TagLine {
    account: String,
    tags: Rc<RefCell<Vec<String>>>,
    pub shown: gtk::Box,
}

impl TagLine {
    fn draw(&self, w: &Rc<Window>) {
        while let Some(child) = self.shown.first_child() {
            self.shown.remove(&child);
        }
        for tag in self.tags.borrow().iter() {
            let button = gtk::Button::builder()
                .label(tag)
                .tooltip_text(t("tags.showAll"))
                .css_classes(["flat", "caption", "tag"])
                .build();
            let (w, tag, account) = (Rc::downgrade(w), tag.clone(), self.account.clone());
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.show_tag(&tag, &account);
                }
            });
            self.shown.append(&button);
        }
        self.shown.set_visible(self.shown.first_child().is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_tag_is_there_once() {
        let tags = ["a".to_string(), "b".to_string()];
        assert_eq!(with_replaced(&tags, "a", Some("c")), ["c", "b"]);
        assert_eq!(with_replaced(&tags, "a", Some("b")), ["b"]);
        assert_eq!(with_replaced(&tags, "a", None), ["b"]);
        assert_eq!(with_replaced(&tags, "x", Some("y")), ["a", "b"]);
    }

    #[test]
    fn a_menu_lists_its_own_tags_then_the_most_used() {
        let known: Vec<Value> = (0..12)
            .map(|n| json!({ "tag": format!("t{n:02}"), "count": n }))
            .collect();
        let had = ["t01".to_string()];
        let offered = tags_to_offer(&had, &known);
        assert_eq!(offered.len(), MOST_TAGS);
        assert_eq!(offered[..3], ["t01", "t11", "t10"]);
        assert_eq!(tags_to_offer(&had, &[]), had);
    }

    #[test]
    fn a_tag_is_kept_as_one_word() {
        assert_eq!(tag_of(" #To Do "), Some("to-do".into()));
        assert_eq!(tag_of("  "), None);
    }

    #[test]
    fn reading_a_folder_of_feeds_leaves_the_others() {
        let folder = json!({ "name": "News", "role": "folder" });
        let (method, params) = reading("rss-1", &folder);
        assert_eq!(method, "rss.markRead");
        assert_eq!(params["thread_id"], "rss-1#rss#all.TmV3cw");
        let inbox = json!({ "name": "INBOX", "role": "inbox" });
        assert_eq!(reading("rss-1", &inbox).0, "mail.markAllRead");
        let (method, params) = reading("ann-x-org", &folder);
        assert_eq!(method, "mail.markAllRead");
        assert_eq!(params["folder_id"], "News");
    }

    #[test]
    fn a_conversation_has_the_tags_of_its_messages() {
        let messages = [
            json!({ "tags": ["b", "a"] }),
            json!({}),
            json!({ "tags": ["a"] }),
        ];
        assert_eq!(tags_on(&messages), ["a", "b"]);
    }
}
