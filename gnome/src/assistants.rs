//! Which AI assistants may work with mail, and the question before one sends
//! or deletes, as in Meron. The server itself is in mcp.rs.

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
        "All accounts".to_string()
    } else {
        let accounts = client["accounts"].as_array().into_iter().flatten();
        let names: Vec<String> = accounts.filter_map(Value::as_str).map(name_of).collect();
        if names.is_empty() {
            "No accounts".to_string()
        } else {
            names.join(", ")
        }
    };
    let mut may = vec!["read"];
    for (key, what) in [("organize", "organize"), ("drafts", "write drafts")] {
        if client[key] == true {
            may.push(what);
        }
    }
    for (key, unasked, what, alone) in [
        (
            "send",
            "send_without_confirmation",
            "send",
            "send without asking",
        ),
        (
            "delete",
            "delete_without_confirmation",
            "delete",
            "delete without asking",
        ),
    ] {
        if client[key] == true {
            may.push(if client[unasked] == true { alone } else { what });
        }
    }
    format!("{accounts} · May {}", may.join(", "))
}

/// A message's sender and day, under its subject.
fn message_line(message: &Value) -> gtk::Box {
    let lines = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let subject = match str_of(message, "subject") {
        subject if subject.trim().is_empty() => "(No subject)".to_string(),
        subject => subject,
    };
    let day = message["date"]
        .as_i64()
        .and_then(|date| glib::DateTime::from_unix_local(date).ok())
        .and_then(|date| date.format("%x %H:%M").ok())
        .map(|date| format!(" · {date}"))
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

    /// The way in from the General page.
    pub fn assistants_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let row = adw::ActionRow::builder()
            .title("AI Assistants")
            .subtitle("Let assistants on this computer work with your mail")
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let w = Rc::downgrade(self);
        row.connect_activated(move |row| {
            let dialog = row
                .ancestor(adw::PreferencesDialog::static_type())
                .and_downcast::<adw::PreferencesDialog>();
            if let (Some(w), Some(dialog)) = (w.upgrade(), dialog) {
                dialog.push_subpage(&w.assistants_page());
            }
        });
        group.add(&row);
        group
    }

    fn assistants_page(self: &Rc<Self>) -> adw::NavigationPage {
        let page = adw::PreferencesPage::new();
        let server = adw::PreferencesGroup::builder()
            .description(
                "Clients that speak MCP can search and read the accounts you choose for them. \
                 They may pass what they read on to their AI provider. Meron has to be running.",
            )
            .build();
        let on = adw::SwitchRow::builder()
            .title("Allow Assistants")
            .active(self.assistants.enabled())
            .build();
        server.add(&on);
        let port = adw::SpinRow::with_range(1024.0, 65535.0, 1.0);
        port.set_title("Port");
        port.set_subtitle(
            "Change it only if another program uses it: clients need the new address",
        );
        port.set_value(f64::from(self.assistants.port()));
        server.add(&port);
        let address = adw::ActionRow::builder()
            .title("Address")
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
                w.say_in_front(&err);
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
                        w.say_in_front(&err);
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
                        let button = keys::copy_button(&url, "Copy Address");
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

        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&page));
        let sub = adw::NavigationPage::builder()
            .title("AI Assistants")
            .child(&view)
            .build();
        let w = Rc::downgrade(self);
        sub.connect_hidden(move |_| {
            if let Some(w) = w.upgrade() {
                w.assistants.changed.take();
            }
        });
        sub
    }

    fn clients_group(self: &Rc<Self>, clients: &[Value]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder().title("Clients").build();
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
                "Client Options",
                vec![
                    ("Edit…", on(|w, client| w.edit_client(client))),
                    (
                        "Replace Credential…",
                        on(|w, client| w.replace_credential(client)),
                    ),
                    ("Revoke…", on(|w, client| w.ask_revoke(client))),
                ],
            ));
            group.add(&row);
        }
        let add = adw::ButtonRow::builder()
            .title("Add Client…")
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
            .title("Recent Activity")
            .description("Since Meron started")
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
                .and_then(|time| time.format("%H:%M"));
            let row = adw::ActionRow::builder()
                .title(str_of(one, "tool"))
                .subtitle(about.join(" · "))
                .use_markup(false)
                .build();
            if one["ok"] != true {
                row.add_suffix(&label("Failed", &["error", "caption"]));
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
            .title("Name")
            .text(str_of(&client, "name"))
            .build();
        about.add(&name);

        let accounts = adw::PreferencesGroup::builder()
            .title("Accounts It Can Read")
            .build();
        let all = switch(
            &accounts,
            "All Accounts",
            "Also those you add later",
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
            .title("What It May Do There")
            .description("Reading is always allowed. These work in mail accounts.")
            .build();
        let is = |key: &str| client[key] == true;
        let organize = switch(
            &may,
            "Organize",
            "Mark as read, star, tag, archive, move, and move to Trash",
            is("organize"),
        );
        let drafts = switch(&may, "Write Drafts", "", is("drafts"));
        let send = switch(&may, "Send", "Email, replies and forwards", is("send"));
        let ask_send = switch(
            &may,
            "Ask Before Sending",
            "",
            !is("send_without_confirmation"),
        );
        let delete = switch(
            &may,
            "Delete Permanently",
            "Picked messages, or everything in Trash",
            is("delete"),
        );
        let ask_delete = switch(
            &may,
            "Ask Before Deleting",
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

        let title = if new { "Add Client" } else { "Edit Client" };
        let rows = Rc::new(rows);
        let (w, called, every, listed) = (self.clone(), name.clone(), all.clone(), rows.clone());
        let (form, done) = feeds::form(
            title,
            if new { "Add" } else { "Save" },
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
        let ask = adw::AlertDialog::new(
            Some("Set Up the Client"),
            Some(
                "Copy this into a client that supports MCP servers over HTTP. The credential is \
                 shown only now: keep it private, and revoke the client if it gets out.",
            ),
        );
        ask.set_extra_child(Some(&card));
        ask.add_responses(&[("close", "_Close"), ("copy", "Co_py")]);
        ask.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
        ask.set_default_response(Some("copy"));
        ask.set_close_response("close");
        let w = self.clone();
        // Over the page behind: the form that made it is on its way out.
        glib::spawn_future_local(async move {
            if ask.choose_future(Some(&w.window)).await == "copy" {
                w.window.clipboard().set_text(&text);
                w.say_in_front("Copied");
            }
        });
    }

    fn replace_credential(self: &Rc<Self>, client: Value) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let title = format!("Replace the Credential for “{}”?", str_of(&client, "name"));
            let body = "The one it has stops working at once. It keeps its accounts and \
                        permissions, and connects again once you give it the new one.";
            if !ask::confirm(&w.front(), &title, body, "_Replace", true).await {
                return;
            }
            match w.renew_client(&str_of(&client, "id")) {
                Ok(token) => w.show_credential(&token),
                Err(err) => w.say_in_front(&err),
            }
        });
    }

    fn ask_revoke(self: &Rc<Self>, client: Value) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let title = format!("Revoke “{}”?", str_of(&client, "name"));
            let body = "It loses access at once, and its credential stops working.";
            if ask::confirm(&w.front(), &title, body, "_Revoke", true).await
                && let Err(err) = w.revoke_client(&str_of(&client, "id"))
            {
                w.say_in_front(&err);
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
            "Send This Message?"
        } else {
            "Permanently Delete These Messages?"
        };
        let from = format!("“{client}” asks, for {}", self.address_of(&account));
        let ask = adw::AlertDialog::new(Some(title), Some(&from));
        ask.set_extra_child(Some(&asked_for(sending, &preview)));
        ask.add_responses(&[
            ("no", "_Reject"),
            ("yes", if sending { "_Send" } else { "_Delete" }),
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
            let notice = gio::Notification::new(&format!("{client} is waiting for you"));
            notice.set_body(Some(if sending {
                "Review a message before it is sent"
            } else {
                "Review messages before they are deleted"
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
                    "Couldn't Send the Message"
                } else {
                    "Couldn't Delete the Messages"
                };
                let failed = adw::AlertDialog::new(Some(what), Some(&failure));
                failed.add_response("close", "_Close");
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
        for (key, title) in [("from", "From"), ("to", "To"), ("cc", "Cc"), ("bcc", "Bcc")] {
            let who = str_of(preview, key);
            if !who.trim().is_empty() {
                lines.append(&wrapped(&format!("{title}: {who}"), &[]));
            }
        }
        if preview["encrypted"] == true {
            lines.append(&wrapped(
                "Answers encrypted mail, so it is sent encrypted, and only if everyone it goes \
                 to has a key.",
                &["dim-label", "caption"],
            ));
        }
        let subject = match str_of(preview, "subject") {
            subject if subject.trim().is_empty() => "(No subject)".to_string(),
            subject => subject,
        };
        lines.append(&wrapped(&subject, &["heading"]));
        lines.append(&wrapped(&str_of(preview, "body"), &[]));
    } else {
        let messages = preview["messages"].as_array().cloned().unwrap_or_default();
        let count = match messages.len() {
            1 => "1 message".to_string(),
            count => format!("{count} messages"),
        };
        let folder = str_of(preview, "folder");
        lines.append(&wrapped(
            &format!("{count} in {folder}. This can't be undone."),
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
            "All accounts · May read"
        );
        assert_eq!(
            named(json!({
                "accounts": ["a", "b"], "send": true, "delete": true,
                "delete_without_confirmation": true,
            })),
            "<a>, <b> · May read, send, delete without asking"
        );
        assert_eq!(named(json!({})), "No accounts · May read");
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
