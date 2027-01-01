//! Which AI assistants may work with mail, and the question before one sends
//! or deletes, as in Meron. The server itself is in mcp.rs.

use super::i18n::{plain, t, tf};
use super::mcp::is_feeds;
use super::{ICON_NAME, Window, ask, feeds, keys, label, str_of};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How much of the recent activity is listed.
const RECENT: usize = 20;

/// What a client is set up with.
fn setup_text(url: &str, token: &str) -> String {
    let setup = json!({ "mcpServers": { "meron": {
        "type": "http", "url": url,
        "headers": { "Authorization": format!("Bearer {token}") },
    } } });
    serde_json::to_string_pretty(&setup).unwrap_or_default()
}

/// What a client may do, in a line.
fn grant_text(client: &Value, name_of: impl Fn(&str) -> String) -> String {
    let accounts = if client["all_accounts"] == true {
        t("kanban.allAccounts").to_string()
    } else {
        let accounts = client["accounts"].as_array().into_iter().flatten();
        let names: Vec<String> = accounts.filter_map(Value::as_str).map(name_of).collect();
        if names.is_empty() {
            t("common.notSelected").to_string()
        } else {
            names.join(", ")
        }
    };
    let mut may = vec![t("mcp.read").to_string()];
    for (key, what) in [
        ("organize", t("mcp.organize")),
        ("drafts", t("folders.roles.drafts")),
    ] {
        if client[key] == true {
            may.push(what.to_string());
        }
    }
    for (key, unasked, what) in [
        ("send", "send_without_confirmation", t("buttons.send")),
        ("delete", "delete_without_confirmation", t("mcp.delete")),
    ] {
        if client[key] == true {
            may.push(if client[unasked] == true {
                format!("{what} ({})", t("mcp.withoutAsking"))
            } else {
                what.to_string()
            });
        }
    }
    format!("{accounts} · {}", may.join(", "))
}

fn time_of(at: &glib::DateTime) -> String {
    let at = chrono::NaiveTime::from_hms_opt(at.hour() as u32, at.minute() as u32, 0);
    super::region::time(at.unwrap_or_default())
}

/// A message's sender and day, under its subject.
fn message_line(message: &Value) -> gtk::Box {
    let lines = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let subject = match str_of(message, "subject") {
        subject if subject.trim().is_empty() => t("threads.noSubject").to_string(),
        subject => subject,
    };
    let day = message["date"]
        .as_i64()
        .and_then(|date| glib::DateTime::from_unix_local(date).ok())
        .map(|date| {
            format!(
                " · {} {}",
                super::region::day_in_numbers(&date),
                time_of(&date)
            )
        })
        .unwrap_or_default();
    lines.append(&wrapped(&subject, &["heading"]));
    let from = format!("{}{day}", str_of(message, "from"));
    lines.append(&wrapped(&from, &["dim-label", "caption"]));
    lines
}

fn wrapped(text: &str, classes: &[&str]) -> gtk::Label {
    let line = label(text, classes);
    line.set_ellipsize(gtk::pango::EllipsizeMode::None);
    line.set_wrap(true);
    line.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    line.set_xalign(0.0);
    line.set_selectable(true);
    // Picked with the mouse: focused, it would come up all selected.
    line.set_can_focus(false);
    line
}

impl Window {
    fn address_of(&self, id: &str) -> String {
        match self.account(id) {
            Some(account) if !is_feeds(id) => match str_of(&account, "email") {
                email if email.is_empty() => str_of(&account, "display_name"),
                email => email,
            },
            Some(account) => str_of(&account, "display_name"),
            None => id.to_string(),
        }
    }

    /// The AI Assistants page under Settings → Advanced.
    pub fn assistants_prefs_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title(t("mcp.title"))
            .name("mcp")
            .icon_name("computer-symbolic")
            .build();
        let server = adw::PreferencesGroup::builder()
            .description(t("mcp.description"))
            .build();
        let on = adw::SwitchRow::builder()
            .title(t("mcp.enable"))
            .active(self.assistants.enabled())
            .build();
        server.add(&on);
        let port = adw::SpinRow::with_range(1024.0, 65535.0, 1.0);
        port.set_title(t("accounts.fields.port"));
        port.set_subtitle(t("mcp.portHint"));
        port.set_value(f64::from(self.assistants.port()));
        server.add(&port);
        let address = adw::ActionRow::builder()
            .title(t("mcp.endpoint"))
            .subtitle(self.assistants.url())
            .css_classes(["property"])
            .build();
        server.add(&address);
        page.add(&server);

        // Each switch is set back when its change didn't hold, which must not
        // count as another change.
        let settling = Rc::new(Cell::new(false));
        let (w, quiet) = (Rc::downgrade(self), settling.clone());
        on.connect_active_notify(move |on| {
            let Some(w) = w.upgrade() else { return };
            if quiet.get() {
                return;
            }
            if let Err(err) = w.enable_assistants(on.is_active()) {
                w.say_in_front(&plain(&err));
                quiet.set(true);
                on.set_active(w.assistants.enabled());
                quiet.set(false);
            }
        });
        // A port is taken once it stands, not at every digit on the way.
        let (w, quiet) = (Rc::downgrade(self), settling.clone());
        let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        port.connect_value_notify(move |port| {
            if quiet.get() {
                return;
            }
            if let Some(source) = waiting.take() {
                source.remove();
            }
            let (w, quiet, port, slot) =
                (w.clone(), quiet.clone(), port.downgrade(), waiting.clone());
            let source =
                glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
                    slot.take();
                    let (Some(w), Some(port)) = (w.upgrade(), port.upgrade()) else {
                        return;
                    };
                    if let Err(err) = w.move_assistants(port.value() as u16) {
                        w.say_in_front(&plain(&err));
                        quiet.set(true);
                        port.set_value(f64::from(w.assistants.port()));
                        quiet.set(false);
                    }
                });
            waiting.replace(Some(source));
        });

        let shown: Rc<RefCell<Vec<adw::PreferencesGroup>>> = Rc::default();
        let was: Rc<RefCell<(Vec<Value>, Vec<Value>)>> = Rc::default();
        let copy: Rc<RefCell<Option<gtk::Button>>> = Rc::default();
        let draw = {
            let (w, page) = (Rc::downgrade(self), page.downgrade());
            let (on, address) = (on.downgrade(), address.downgrade());
            move || {
                let (Some(w), Some(page)) = (w.upgrade(), page.upgrade()) else {
                    return;
                };
                if let Some(on) = on.upgrade() {
                    settling.set(true);
                    on.set_active(w.assistants.enabled());
                    settling.set(false);
                    let error = w.assistants.error();
                    on.set_subtitle(&glib::markup_escape_text(&error));
                }
                if let Some(address) = address.upgrade() {
                    let url = w.assistants.url();
                    if copy.borrow().is_none() || address.subtitle().as_deref() != Some(&url) {
                        if let Some(old) = copy.take() {
                            address.remove(&old);
                        }
                        let button = keys::copy_button(&url, t("common.copy"));
                        address.add_suffix(&button);
                        copy.replace(Some(button));
                        address.set_subtitle(&url);
                    }
                    address.set_visible(w.assistants.running());
                }
                let now = (w.assistants.clients(), w.assistants.activity());
                if !shown.borrow().is_empty() && *was.borrow() == now {
                    return;
                }
                let groups = vec![w.clients_group(&now.0), w.activity_group(&now.1)];
                was.replace(now);
                for old in shown.replace(groups.clone()) {
                    page.remove(&old);
                }
                for group in &groups {
                    page.add(group);
                }
            }
        };
        draw();
        // Every call a client makes tells; several in a row are drawn once.
        let queued = Rc::new(Cell::new(false));
        let draw = Rc::new(draw);
        self.assistants.changed.replace(Some(Rc::new(move || {
            if queued.replace(true) {
                return;
            }
            let (queued, draw) = (queued.clone(), draw.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                queued.set(false);
                draw();
            });
        })));

        page
    }

    fn clients_group(self: &Rc<Self>, clients: &[Value]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("mcp.clients"))
            .build();
        for client in clients {
            let row = adw::ActionRow::builder()
                .title(str_of(client, "name"))
                .subtitle(grant_text(client, |id| self.address_of(id)))
                .use_markup(false)
                .build();
            let on = |run: fn(&Rc<Window>, Value)| -> Rc<dyn Fn()> {
                let (w, client) = (Rc::downgrade(self), client.clone());
                Rc::new(move || {
                    if let Some(w) = w.upgrade() {
                        run(&w, client.clone());
                    }
                })
            };
            row.add_suffix(&ask::menu(
                "view-more-symbolic",
                t("common.more"),
                vec![
                    (
                        "document-edit-symbolic",
                        t("buttons.edit"),
                        on(|w, client| w.edit_client(client)),
                    ),
                    (
                        "view-refresh-symbolic",
                        t("mcp.regenerate"),
                        on(|w, client| w.replace_credential(client)),
                    ),
                    (
                        "user-trash-symbolic",
                        t("mcp.revoke"),
                        on(|w, client| w.ask_revoke(client)),
                    ),
                ],
            ));
            group.add(&row);
        }
        let add = adw::ButtonRow::builder()
            .title(t("mcp.addClient"))
            .start_icon_name("list-add-symbolic")
            .build();
        let w = Rc::downgrade(self);
        add.connect_activated(move |_| {
            if let Some(w) = w.upgrade() {
                w.edit_client(json!({}));
            }
        });
        group.add(&add);
        group
    }

    fn activity_group(&self, activity: &[Value]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("rules.activity"))
            .description(t("mcp.activity"))
            .visible(!activity.is_empty())
            .build();
        for one in activity.iter().rev().take(RECENT) {
            let account = str_of(one, "account");
            let mut about = vec![str_of(one, "client")];
            if !account.is_empty() {
                about.push(self.address_of(&account));
            }
            let time = glib::DateTime::from_iso8601(&str_of(one, "time"), None)
                .and_then(|time| time.to_local())
                .map(|time| time_of(&time));
            let row = adw::ActionRow::builder()
                .title(str_of(one, "tool"))
                .subtitle(about.join(" · "))
                .use_markup(false)
                .build();
            if one["ok"] != true {
                row.add_suffix(&label(t("mcp.failed"), &["error", "caption"]));
            }
            if let Ok(time) = time {
                row.add_suffix(&label(&time, &["dim-label", "caption"]));
            }
            group.add(&row);
        }
        group
    }

    fn edit_client(self: &Rc<Self>, client: Value) {
        let new = str_of(&client, "id").is_empty();
        let switch = |group: &adw::PreferencesGroup, title: &str, hint: &str, on: bool| {
            let row = adw::SwitchRow::builder()
                .title(title)
                .subtitle(hint)
                .use_markup(false)
                .active(on)
                .build();
            group.add(&row);
            row
        };
        let about = adw::PreferencesGroup::new();
        let name = adw::EntryRow::builder()
            .title(t("mcp.name"))
            .text(str_of(&client, "name"))
            .build();
        about.add(&name);

        let accounts = adw::PreferencesGroup::builder()
            .title(t("mcp.accounts"))
            .build();
        let all = switch(
            &accounts,
            t("kanban.allAccounts"),
            t("mcp.allAccounts"),
            client["all_accounts"] == true,
        );
        let picked = |id: &str| {
            let accounts = client["accounts"].as_array();
            accounts.is_some_and(|accounts| accounts.iter().any(|one| one == id))
        };
        let mut rows: Vec<(String, adw::SwitchRow)> = Vec::new();
        for account in self.accounts.borrow().iter() {
            let id = str_of(account, "id");
            let row = switch(&accounts, &self.address_of(&id), "", picked(&id));
            all.bind_property("active", &row, "visible")
                .sync_create()
                .invert_boolean()
                .build();
            rows.push((id, row));
        }

        let may = adw::PreferencesGroup::builder()
            .title(t("mcp.permissions"))
            .description(t("mcp.readPermission"))
            .build();
        let is = |key: &str| client[key] == true;
        let organize = switch(
            &may,
            t("mcp.organize"),
            t("mcp.organizePermission"),
            is("organize"),
        );
        let drafts = switch(&may, t("folders.roles.drafts"), "", is("drafts"));
        let send = switch(&may, t("buttons.send"), t("mcp.sendPermission"), is("send"));
        let ask_send = switch(
            &may,
            t("mcp.sendConfirmation"),
            "",
            !is("send_without_confirmation"),
        );
        let delete = switch(
            &may,
            t("mcp.approveDelete"),
            t("mcp.deletePermission"),
            is("delete"),
        );
        let ask_delete = switch(
            &may,
            t("mcp.deleteConfirmation"),
            "",
            !is("delete_without_confirmation"),
        );
        for (what, asks) in [(&send, &ask_send), (&delete, &ask_delete)] {
            what.bind_property("active", asks, "visible")
                .sync_create()
                .build();
            // Given again, it starts out asking.
            let asks = asks.downgrade();
            what.connect_active_notify(move |what| {
                if let Some(asks) = asks.upgrade().filter(|_| !what.is_active()) {
                    asks.set_active(true);
                }
            });
        }

        let title = if new {
            t("mcp.addClient")
        } else {
            t("mcp.editClient")
        };
        let rows = Rc::new(rows);
        let (w, called, every, listed) = (self.clone(), name.clone(), all.clone(), rows.clone());
        let (form, done) = feeds::form(
            title,
            if new {
                t("common.add")
            } else {
                t("buttons.save")
            },
            &[&about, &accounts, &may],
            move || {
                // What this app has no switch for stays as it was.
                let mut changed = client.clone();
                changed["name"] = json!(called.text().as_str());
                changed["all_accounts"] = json!(every.is_active());
                let picked = listed.iter().filter(|(_, row)| row.is_active());
                changed["accounts"] = picked.map(|(id, _)| json!(id)).collect();
                for (key, row) in [
                    ("organize", &organize),
                    ("drafts", &drafts),
                    ("send", &send),
                    ("delete", &delete),
                ] {
                    changed[key] = json!(row.is_active());
                }
                changed["send_without_confirmation"] = json!(!ask_send.is_active());
                changed["delete_without_confirmation"] = json!(!ask_delete.is_active());
                let w = w.clone();
                async move {
                    if let Some(token) = w.keep_client(changed)? {
                        w.show_credential(&token);
                    }
                    Ok(())
                }
            },
        );
        form.set_content_height(640);
        let ready = {
            // The rows run this themselves: held here, they would outlive
            // the form.
            let (name, all) = (name.downgrade(), all.downgrade());
            let rows: Vec<_> = rows.iter().map(|(_, row)| row.downgrade()).collect();
            let done = done.downgrade();
            move || {
                let (Some(name), Some(all)) = (name.upgrade(), all.upgrade()) else {
                    return;
                };
                let mut each = rows.iter().filter_map(|row| row.upgrade());
                let some = all.is_active() || each.any(|row| row.is_active());
                if let Some(done) = done.upgrade() {
                    done.set_sensitive(some && !name.text().trim().is_empty());
                }
            }
        };
        ready();
        let ready = Rc::new(ready);
        let on_name = ready.clone();
        name.connect_changed(move |_| on_name());
        for row in rows.iter().map(|(_, row)| row).chain([&all]) {
            let ready = ready.clone();
            row.connect_active_notify(move |_| ready());
        }
        form.present(Some(&self.front()));
        if new {
            name.grab_focus();
        }
    }

    /// The one time a credential can be seen.
    fn show_credential(self: &Rc<Self>, token: &str) {
        let text = setup_text(&self.assistants.url(), token);
        let shown = gtk::Label::builder()
            .label(&text)
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::Char)
            .xalign(0.0)
            .css_classes(["monospace", "caption"])
            .can_focus(false)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let card = gtk::Box::builder().css_classes(["card"]).build();
        card.append(&shown);
        let ask =
            adw::AlertDialog::new(Some(t("mcp.configuration")), Some(t("mcp.credentialHint")));
        ask.set_extra_child(Some(&card));
        ask.add_responses(&[("close", t("buttons.close")), ("copy", t("common.copy"))]);
        ask.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
        ask.set_default_response(Some("copy"));
        ask.set_close_response("close");
        let w = self.clone();
        // Over the page behind: the form that made it is on its way out.
        glib::spawn_future_local(async move {
            if ask.choose_future(Some(&w.window)).await == "copy" {
                w.window.clipboard().set_text(&text);
                w.say_in_front(t("common.copied"));
            }
        });
    }

    fn replace_credential(self: &Rc<Self>, client: Value) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let title = tf("mcp.regenerateTitle", &[("name", &str_of(&client, "name"))]);
            let body = t("mcp.regenerateMessage");
            if !ask::confirm(
                &w.front(),
                &title,
                body,
                t("crypto.account.replaceAction"),
                true,
            )
            .await
            {
                return;
            }
            match w.renew_client(&str_of(&client, "id")) {
                Ok(token) => w.show_credential(&token),
                Err(err) => w.say_in_front(&plain(&err)),
            }
        });
    }

    fn ask_revoke(self: &Rc<Self>, client: Value) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let title = tf("mcp.revokeTitle", &[("name", &str_of(&client, "name"))]);
            let body = t("mcp.revokeMessage");
            if ask::confirm(&w.front(), &title, body, t("mcp.revoke"), true).await
                && let Err(err) = w.revoke_client(&str_of(&client, "id"))
            {
                w.say_in_front(&plain(&err));
            }
        });
    }

    /// Put the oldest waiting request to the user, and take away the question
    /// of one that no longer waits.
    pub fn ask_next(self: &Rc<Self>) {
        let waiting: Option<(String, String, String, &'static str, Value)> = {
            let operations = self.assistants.operations.borrow();
            let mut waiting = operations
                .iter()
                .filter(|op| op.status == "pending_approval");
            let asking = self.assistants.asking.borrow();
            match &*asking {
                Some((id, _)) if waiting.clone().any(|op| op.id == *id) => return,
                _ => {}
            }
            waiting.next().map(|op| {
                let (id, client) = (op.id.clone(), op.client.clone());
                (id, client, op.account.clone(), op.tool, op.preview.clone())
            })
        };
        if let Some((_, old)) = self.assistants.asking.take() {
            old.force_close();
        }
        let app = self.window.application();
        let Some((id, client, account, tool, preview)) = waiting else {
            if let Some(app) = app {
                app.withdraw_notification("assistant-asks");
            }
            return;
        };
        let sending = tool == "send_message";
        let title = if sending {
            t("mcp.approveSendTitle")
        } else {
            t("mcp.approveDeleteTitle")
        };
        let from = tf(
            "mcp.asks",
            &[("client", &client), ("address", &self.address_of(&account))],
        );
        let ask = adw::AlertDialog::new(Some(title), Some(&from));
        ask.set_extra_child(Some(&asked_for(sending, &preview)));
        ask.add_responses(&[
            ("no", t("mcp.reject")),
            (
                "yes",
                if sending {
                    t("buttons.send")
                } else {
                    t("buttons.delete")
                },
            ),
        ]);
        ask.set_response_appearance(
            "yes",
            if sending {
                adw::ResponseAppearance::Suggested
            } else {
                adw::ResponseAppearance::Destructive
            },
        );
        // It comes up on its own, maybe while the user types: no key they
        // were about to press may say yes.
        ask.set_close_response("no");
        ask.set_response_enabled("yes", false);
        let opening = ask.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
            if let Some(ask) = opening.upgrade() {
                ask.set_response_enabled("yes", true);
            }
        });
        self.assistants
            .asking
            .replace(Some((id.clone(), ask.clone())));
        if let Some(app) = app.filter(|_| !self.window.is_active()) {
            let notice = gio::Notification::new(&tf("mcp.waiting", &[("client", &client)]));
            notice.set_body(Some(if sending {
                t("mcp.approveSendTitle")
            } else {
                t("mcp.approveDeleteTitle")
            }));
            notice.set_icon(&gio::ThemedIcon::new(ICON_NAME));
            app.send_notification(Some("assistant-asks"), &notice);
        }
        let (w, front) = (self.clone(), self.front());
        glib::spawn_future_local(async move {
            let yes = ask.choose_future(Some(&front)).await == "yes";
            // Taken away: its request ended, and another may be asked by now.
            let current = {
                let asking = w.assistants.asking.borrow();
                asking.as_ref().is_some_and(|(asked, _)| *asked == id)
            };
            if !current {
                return;
            }
            w.assistants.asking.take();
            if let Some(failure) = w.resolve_request(&id, yes).await {
                let what = if sending {
                    t("compose.toast.sendFailed")
                } else {
                    t("notification.deleteFailed")
                };
                let failed = adw::AlertDialog::new(Some(what), Some(&failure));
                failed.add_response("close", t("buttons.close"));
                failed.present(Some(&w.front()));
            }
            w.tend_requests();
        });
    }
}

/// What is to be sent or deleted, whole.
fn asked_for(sending: bool, preview: &Value) -> gtk::ScrolledWindow {
    let lines = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .build();
    if sending {
        for (key, title) in [
            ("from", t("composer.fields.from")),
            ("to", t("composer.fields.to")),
            ("cc", t("composer.fields.cc")),
            ("bcc", t("composer.fields.bcc")),
        ] {
            let who = str_of(preview, key);
            if !who.trim().is_empty() {
                lines.append(&wrapped(&format!("{title}: {who}"), &[]));
            }
        }
        if preview["encrypted"] == true {
            lines.append(&wrapped(t("mcp.sendsEncrypted"), &["dim-label", "caption"]));
        }
        let subject = match str_of(preview, "subject") {
            subject if subject.trim().is_empty() => t("threads.noSubject").to_string(),
            subject => subject,
        };
        lines.append(&wrapped(&subject, &["heading"]));
        lines.append(&wrapped(&str_of(preview, "body"), &[]));
    } else {
        let messages = preview["messages"].as_array().cloned().unwrap_or_default();
        let count = tf("chat.messagesCount", &[("count", &messages.len())]);
        let folder = str_of(preview, "folder");
        lines.append(&wrapped(
            &format!("{count} · {folder}. {}", t("mcp.irreversible")),
            &["error"],
        ));
        for message in &messages {
            lines.append(&message_line(message));
        }
    }
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(360)
        .child(&lines)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_in_words() {
        let named = |client: Value| grant_text(&client, |id| format!("<{id}>"));
        assert_eq!(
            named(json!({ "all_accounts": true })),
            "All accounts · Read"
        );
        assert_eq!(
            named(json!({
                "accounts": ["a", "b"], "send": true, "delete": true,
                "delete_without_confirmation": true,
            })),
            "<a>, <b> · Read, Send, Permanently delete (Allow without asking)"
        );
        assert_eq!(named(json!({})), "Not selected · Read");
    }

    #[test]
    fn a_client_is_set_up_with_the_address_and_its_credential() {
        let text = setup_text("http://127.0.0.1:43827/mcp", "abc");
        let setup: Value = serde_json::from_str(&text).unwrap();
        let server = &setup["mcpServers"]["meron"];
        assert_eq!(server["url"], "http://127.0.0.1:43827/mcp");
        assert_eq!(server["headers"]["Authorization"], "Bearer abc");
    }
}
