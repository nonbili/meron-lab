//! The head of an open conversation: its title, who takes part, and what can be
//! done with it.

use super::i18n::{plain, t};
use super::marks::Mark;
use super::reader::{
    MailThread, Place, Redraw, ShowFormatted, round_button, selectable_once_clicked, taking_part,
};
use super::stack::Stack;
use super::{Window, label, str_of};
use crate::compose::Draft;
use crate::hotkeys;
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

impl Window {
    /// Subject, who takes part, and Meron's conversation actions: archive,
    /// delete, add to Tasks, star, and more.
    /// Returns the header to scroll with the conversation, and the actions to
    /// float over it: archive to star at the start, more at the end.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn conversation_header(
        self: Rc<Self>,
        ids: &MailThread,
        thread_id: &str,
        subject: &str,
        conversation: &Rc<RefCell<Vec<Value>>>,
        starred: bool,
        (other, address): (&str, &str),
        place: Place,
        formatting: Option<ShowFormatted>,
        stack: Rc<RefCell<Option<Rc<Stack>>>>,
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
        selectable_once_clicked(&title);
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
            let archive = round_button("folder-symbolic", t("notification.actionArchive"));
            let (w, params, of) = (self.clone(), ids.params(), ids.clone());
            archive.connect_clicked(move |button| {
                w.clone().remove_thread(
                    &of,
                    button,
                    "messages.archive",
                    params.clone(),
                    t("notification.archivedTitle"),
                )
            });
            tools.push(("archive", archive));
        }
        if place.spammable {
            let spam = round_button("mail-mark-junk-symbolic", t("threads.actions.markAsSpam"));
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
                t("threads.actions.deleteForever")
            } else {
                t("buttons.delete")
            },
        );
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
                    t("mail.toast.threadMovedToTrash"),
                );
                return;
            }
            // As in Meron: what can't be undone is asked about first.
            let ask = adw::AlertDialog::new(
                Some(t("threads.actions.deleteForever")),
                Some(t("chat.deleteConversationForeverText")),
            );
            ask.add_responses(&[
                ("cancel", t("buttons.cancel")),
                ("delete", t("buttons.delete")),
            ]);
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
                        t("chat.messageDeleted"),
                    );
                }
            });
            ask.present(Some(&over));
        });
        tools.push(("delete", delete));

        // Adding to Tasks is real: the task links back to this conversation.
        let task = round_button("checkbox-checked-symbolic", t("tasks.addFromMessage"));
        if self.prefs.tasks() {
            self.follow_task(&task, subject, &ids.account, thread_id);
            tools.push(("tasks", task));
        }

        let star = gtk::ToggleButton::builder()
            .icon_name(if starred {
                "starred-symbolic"
            } else {
                "meron-star-symbolic"
            })
            .tooltip_text(if starred {
                t("chat.unstar")
            } else {
                t("chat.star")
            })
            .active(starred)
            .build();
        star.add_css_class("flat");
        star.add_css_class("circular");
        if starred {
            star.add_css_class("star");
        }
        let w = self.clone();
        let row = json!({
            "thread_id": thread_id,
            "account_id": ids.account,
            "folder_id": ids.folder,
            "folder_role": messages
                .iter()
                .find(|message| str_of(message, "folder_id") == ids.folder)
                .map(|message| message["folder_role"].clone()),
        });
        let of = row.clone();
        // Set back, it asks for nothing.
        let undoing = Rc::new(Cell::new(false));
        // As the server has it, and how many times it is asked for another.
        let kept = Rc::new((Cell::new(starred), Cell::new(0u32)));
        star.connect_toggled(move |star| {
            let on = star.is_active();
            star.set_icon_name(if on {
                "starred-symbolic"
            } else {
                "meron-star-symbolic"
            });
            star.set_tooltip_text(Some(if on { t("chat.unstar") } else { t("chat.star") }));
            if on {
                star.add_css_class("star");
            } else {
                star.remove_css_class("star");
            }
            let w = w.clone();
            if undoing.get() {
                return;
            }
            let (of, star, undoing) = (of.clone(), star.downgrade(), undoing.clone());
            let kept = kept.clone();
            glib::spawn_future_local(async move {
                let (stored, asked) = &*kept;
                asked.set(asked.get() + 1);
                if w.mark(&of, Mark::Star(on)).await {
                    stored.set(on);
                }
                asked.set(asked.get() - 1);
                if let Some(star) = star.upgrade()
                    && asked.get() == 0
                {
                    undoing.set(true);
                    star.set_active(stored.get());
                    undoing.set(false);
                }
            });
        });
        tools.push(("unread", self.unread_button(&row, &as_shown, changed)));
        tools.push(("star", star.upcast()));

        let print = round_button("document-print-symbolic", t("chat.actions.print"));
        let (w, all) = (self.clone(), as_shown.clone());
        print.connect_clicked(move |_| w.print_messages(&all()));
        tools.push(("print", print));
        let save = round_button("document-save-symbolic", t("chat.actions.saveAsEml"));
        let (w, all) = (self.clone(), as_shown.clone());
        save.connect_clicked(move |_| w.save_messages(&all()));
        if self.core.offers("messages.saveRaw") {
            tools.push(("saveEml", save));
        }
        let window = round_button("window-new-symbolic", t("threads.actions.openInNewWindow"));
        let (w, of, name) = (self.clone(), ids.clone(), subject.to_string());
        window.connect_clicked(move |_| w.open_in_window(&of, &name, starred, place));
        tools.push(("openInNewWindow", window));
        // Local folders get no new mail to be told of.
        if ids.account != "local" && self.core.offers("mail.setMuted") {
            let muted = messages.iter().any(|message| message["muted"] == true);
            tools.push(("mute", self.mute_button(thread_id, muted)));
        }

        for (id, button) in &tools {
            button.set_widget_name(&hotkeys::tool_name(id));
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

        // The key for it marks unread, as it does in a list, whatever the
        // button would: that one may be about to read what is opening.
        let key = gtk::Button::builder().visible(false).build();
        key.set_widget_name(hotkeys::UNREAD);
        let w = self.clone();
        key.connect_clicked(move |_| w.mark_thread(&row, Mark::Read(false)));
        actions.append(&key);

        // More: replying in the full editor, and what isn't pinned.
        let more_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        more_box.add_css_class(crate::palette::OFFERED);
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-horizontal-symbolic")
            .tooltip_text(t("chat.moreActions"))
            .popover(
                &gtk::Popover::builder()
                    .child(&more_box)
                    .has_arrow(false)
                    .css_classes(["menu-list"])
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
        let reply_button = item("mail-reply-sender-symbolic", t("chat.actions.reply"));
        reply_button.set_widget_name(hotkeys::REPLY);
        // Each answers the messages there are by the time it is pressed.
        let answer = {
            let (w, all) = (self.clone(), as_shown.clone());
            let (account, subject) = (ids.account.clone(), subject.to_string());
            move || w.answer_conversation(&account, &all(), &subject)
        };
        let (w, menu, reply) = (self.clone(), more.downgrade(), answer.clone());
        reply_button.connect_clicked(move |_| {
            close(&menu);
            w.compose(reply().0);
        });
        let all_button = item("mail-reply-all-symbolic", t("chat.actions.replyAll"));
        all_button.set_widget_name(hotkeys::REPLY_ALL);
        let (w, menu) = (self.clone(), more.downgrade());
        all_button.connect_clicked(move |_| {
            close(&menu);
            let (reply, extras) = answer();
            w.compose(Draft {
                cc: crate::compose::cc_with(&reply.cc, &extras),
                ..reply
            });
        });
        // Only where it adds someone to the plain reply.
        let adds = |messages: &[Value]| !crate::compose::reply_all_extras(messages).is_empty();
        all_button.set_visible(adds(messages));
        let (shown, as_changed) = (all_button.downgrade(), as_shown.clone());
        changed.borrow_mut().push(Rc::new(move || {
            if let Some(shown) = shown.upgrade() {
                shown.set_visible(adds(&as_changed()));
            }
        }));
        let forward_button = item("mail-forward-symbolic", t("chat.actions.forward"));
        forward_button.set_widget_name(hotkeys::FORWARD);
        let (w, menu) = (self.clone(), more.downgrade());
        let (account, name) = (ids.account.clone(), subject.to_string());
        forward_button.connect_clicked(move |_| {
            close(&menu);
            w.forward(&account, &as_shown(), &name);
        });
        more_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        if let Some(show) = formatting {
            let toggle = gtk::ToggleButton::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("text-x-generic-symbolic")
                        .label(t("settings.account.renderHtmlMessages"))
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
        {
            let all = item("view-list-symbolic", t("chat.expandAll"));
            let menu = more.downgrade();
            let opening = stack.clone();
            all.connect_clicked(move |_| {
                close(&menu);
                if let Some(stack) = &*opening.borrow() {
                    stack.show_all(stack.any_closed());
                }
            });
            more.popover().expect("popover set").connect_show(move |_| {
                let stack = stack.borrow().clone();
                let Some(stack) = stack.filter(|stack| stack.is_several()) else {
                    return all.set_visible(false);
                };
                all.set_visible(true);
                if let Some(look) = all.child().and_downcast::<adw::ButtonContent>() {
                    look.set_label(if stack.any_closed() {
                        t("chat.expandAll")
                    } else {
                        t("chat.collapseAll")
                    });
                }
            });
        }
        // Only while the conversation is in the tab that follows the list.
        let keep = item("tab-new-symbolic", t("chat.keepTabOpen"));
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
        more_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        // Each with its icon.
        let mut others: Vec<crate::ask::Choice> = Vec::new();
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
                t("tags.title"),
                Rc::new(move || run(&|w, ids| w.edit_tags(ids, &tags))),
            ));
        }
        if self.prefs.tasks() {
            let (run, title) = (run.clone(), subject.to_string());
            let thread = thread_id.to_string();
            others.push((
                "alarm-symbolic",
                t("tasks.remindMe"),
                Rc::new(move || run(&|w, ids| w.ask_to_remind(&title, &ids.account, &thread))),
            ));
        }
        for (icon, text, run) in others {
            let menu = more.downgrade();
            let entry = item(icon, text);
            if icon == "meron-tag-symbolic" {
                entry.set_widget_name(&hotkeys::tool_name("tags"));
            }
            entry.connect_clicked(move |_| {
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
        let avatar = crate::avatar::new(40, Some(other), true);
        self.picture(&avatar, address);
        avatar.set_valign(gtk::Align::Start);
        header.append(&avatar);
        header.append(&names);
        (header, actions, more_pill)
    }

    /// Marks a conversation read where something in it is unread, else unread.
    /// Its tooltip says which.
    fn unread_button(
        self: &Rc<Self>,
        row: &Value,
        messages: &(impl Fn() -> Vec<Value> + Clone + 'static),
        changed: &RefCell<Vec<Redraw>>,
    ) -> gtk::Button {
        let button = round_button("mail-unread-symbolic", t("threads.actions.markAsUnread"));
        let look: Redraw = {
            let (button, messages) = (button.downgrade(), messages.clone());
            Rc::new(move || {
                let Some(button) = button.upgrade() else {
                    return;
                };
                let (icon, text) = match has_unread(&messages()) {
                    true => ("meron-mail-read-symbolic", t("threads.actions.markAsRead")),
                    false => ("mail-unread-symbolic", t("threads.actions.markAsUnread")),
                };
                button.set_icon_name(icon);
                button.set_tooltip_text(Some(text));
            })
        };
        look();
        changed.borrow_mut().push(look);
        let (w, row, messages) = (Rc::downgrade(self), row.clone(), messages.clone());
        button.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.mark_thread(&row, Mark::Read(has_unread(&messages())));
            }
        });
        button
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
            button.set_tooltip_text(Some(if muted {
                t("chats.unmute")
            } else {
                t("chats.mute")
            }));
        };
        let button = round_button("notifications-disabled-symbolic", t("chats.mute"));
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
                    return w.say(&plain(&err));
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
}

fn has_unread(messages: &[Value]) -> bool {
    messages.iter().any(|message| message["unread"] == true)
}
