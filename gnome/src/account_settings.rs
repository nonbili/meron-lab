//! Preferences: the accounts, and each one's settings. A switch or a choice
//! holds at once; text is saved as it is applied, or as the page is left.

use super::i18n::{Msg, because, fill_in, msg, t, tf};
use super::settings::SettingsDialog;
use super::sync::Removal;
use super::{Window, is_feeds, signature, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How an account signs, as the core names it, and as its row does.
const SIGNING: [(&str, Msg); 3] = [
    ("global", msg("settings.signature.modeGlobal")),
    ("none", msg("composer.signature.none")),
    ("custom", msg("settings.signature.modeCustom")),
];

/// Whether `text` can be an address to send from.
fn is_address(text: &str) -> bool {
    let text = text.trim();
    text.split_once('@').is_some_and(|(name, domain)| {
        !name.is_empty()
            && !domain.is_empty()
            && !domain.contains('@')
            && !text.contains(|c: char| c.is_whitespace() || "<>,;\"()".contains(c))
    })
}

/// How a server is reached, as the core names them.
const SECURITIES: [&str; 3] = ["tls", "starttls", "none"];

/// Whether other addresses can send through `account`.
fn can_send(account: &Value) -> bool {
    !super::is_feeds(account) && account["auth_type"] != "local" && account["id"] != "local"
}

/// What an alias sends through when not through its account's own server.
pub(crate) fn through(alias: &Value, accounts: &[Value]) -> Option<String> {
    if let Some(host) = alias["smtp"]["host"].as_str() {
        return Some(host.to_string());
    }
    let via = str_of(alias, "send_via");
    accounts
        .iter()
        .find(|account| !via.is_empty() && str_of(account, "id") == via)
        .map(|account| str_of(account, "email"))
}

/// `alias` by another name, sending through the account `via` or its own one.
fn alias_set(alias: &Value, name: &str, via: Option<&str>) -> Value {
    let mut alias = alias.clone();
    alias["name"] = json!(name.trim());
    match via {
        Some(via) => alias["send_via"] = json!(via),
        None => {
            if let Some(alias) = alias.as_object_mut() {
                alias.remove("send_via");
            }
        }
    }
    alias
}

/// The account's aliases with one more, or None if it has that address.
fn with_alias(account: &Value, name: &str, email: &str) -> Option<Vec<Value>> {
    let email = email.trim();
    let mut aliases = account["aliases"].as_array().cloned().unwrap_or_default();
    let known = str_of(account, "email").eq_ignore_ascii_case(email)
        || aliases
            .iter()
            .any(|alias| str_of(alias, "email").eq_ignore_ascii_case(email));
    if known {
        return None;
    }
    aliases.push(json!({ "email": email, "name": name.trim() }));
    Some(aliases)
}

impl Window {
    /// Change one of an account's settings, then read the accounts again.
    /// Whether it took.
    pub async fn set_account(self: &Rc<Self>, method: &str, params: Value) -> bool {
        let result = self.core.call(method, params).await;
        if let Err(err) = &result {
            self.say_in_front(&because(t("mobile.status.accountSettingsFailed"), &err));
        }
        self.read_accounts().await;
        // The strip shows its name.
        self.clone().load_badges();
        result.is_ok()
    }

    /// Say something over the open dialog, which covers the window's toasts.
    pub fn say_in_front(&self, text: &str) {
        let toast = adw::Toast::new(text);
        toast.set_use_markup(false);
        if let Some(settings) = self
            .settings_dialog
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade())
        {
            settings.toasts().add_toast(toast);
            return;
        }
        // Not the dialog in front: that may be a question still fading.
        let dialogs = self.window.dialogs();
        let front = (0..dialogs.n_items())
            .rev()
            .find_map(|at| dialogs.item(at).and_downcast::<adw::PreferencesDialog>());
        match front {
            Some(dialog) => dialog.add_toast(toast),
            None => self.toasts.add_toast(toast),
        }
    }

    pub fn account(&self, id: &str) -> Option<Value> {
        self.accounts
            .borrow()
            .iter()
            .find(|account| str_of(account, "id") == id)
            .cloned()
    }

    pub fn account_settings_page(
        self: &Rc<Self>,
        dialog: &SettingsDialog,
        id: &str,
    ) -> Option<adw::PreferencesPage> {
        let account = self.account(id)?;
        let feeds = is_feeds(&account);
        let mail = !feeds && id != "local";
        let page = adw::PreferencesPage::new();

        // Permanent slots for servers and certificates so reconnecting or
        // background account refreshes update in-place without tearing down
        // unsaved edits (like the signature) or moving groups around.
        type CallbackSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
        let top_servers = adw::PreferencesGroup::builder().visible(false).build();
        let normal_servers = adw::PreferencesGroup::builder().visible(false).build();
        let cert_group = adw::PreferencesGroup::builder()
            .title(t("settings.account.certificates"))
            .description("")
            .visible(false)
            .build();
        let top_row: Rc<RefCell<Option<gtk::Widget>>> = Rc::default();
        let normal_rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
        let cert_rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
        let last_conn: Rc<RefCell<Option<Vec<String>>>> = Rc::default();
        let refresh_servers: CallbackSlot = Rc::default();
        let on_connected: Rc<dyn Fn()> = {
            let refresh_servers = refresh_servers.clone();
            Rc::new(move || {
                if let Some(cb) = refresh_servers.borrow().clone() {
                    cb();
                }
            })
        };
        let mut servers_filled: Option<Rc<dyn Fn()>> = None;
        if mail {
            page.add(&top_servers);
            let (w, weak_dialog, id) = (Rc::downgrade(self), dialog.downgrade(), id.to_string());
            let (top_servers, normal_servers, cert_group) = (
                top_servers.downgrade(),
                normal_servers.downgrade(),
                cert_group.downgrade(),
            );
            let (top_row, normal_rows, cert_rows) =
                (top_row.clone(), normal_rows.clone(), cert_rows.clone());
            let on_connected = on_connected.clone();
            let offers_cert = self.core.offers("account.setCertPin");
            let fill: Rc<dyn Fn()> = Rc::new(move || {
                let (Some(w), Some(dialog), Some(top), Some(normal), Some(certs)) = (
                    w.upgrade(),
                    weak_dialog.upgrade(),
                    top_servers.upgrade(),
                    normal_servers.upgrade(),
                    cert_group.upgrade(),
                ) else {
                    return;
                };
                let Some(account) = w.account(&id) else {
                    return;
                };
                let state = vec![
                    (account["needs_reconnect"] == true).to_string(),
                    (account["from_sync"] == true).to_string(),
                    str_of(&account, "imap_host"),
                    account["imap_port"].to_string(),
                    str_of(&account, "smtp_host"),
                    account["smtp_port"].to_string(),
                    account["tls"].to_string(),
                    account["starttls"].to_string(),
                    account["smtp_tls"].to_string(),
                    account["smtp_starttls"].to_string(),
                    str_of(&account, "cert_pin"),
                    str_of(&account, "smtp_cert_pin"),
                ];
                if last_conn.borrow().as_ref() == Some(&state) {
                    return;
                }
                last_conn.replace(Some(state));

                if let Some(old) = top_row.take() {
                    top.remove(&old);
                }
                for old in normal_rows.take() {
                    normal.remove(&old);
                }
                top.set_visible(false);
                normal.set_visible(false);
                let lost = account["needs_reconnect"] == true;
                let slot = if lost { &top } else { &normal };
                if let Some(row) =
                    w.fill_servers_group(&dialog, &account, slot, on_connected.clone())
                {
                    if lost {
                        top_row.replace(row);
                    } else {
                        normal_rows.replace(row.into_iter().collect());
                    }
                    slot.set_visible(true);
                }
                let rows = w.fill_provider_servers(&account, &normal, on_connected.clone());
                if !rows.is_empty() {
                    normal_rows.replace(rows);
                    normal.set_visible(true);
                }
                if offers_cert {
                    for old in cert_rows.take() {
                        certs.remove(&old);
                    }
                    let rows = w.fill_certificate_group(&account, &certs);
                    cert_rows.replace(rows);
                    certs.set_visible(true);
                }
            });
            refresh_servers.replace(Some(fill.clone()));
            fill();
            servers_filled = Some(fill);
            dialog.on_page_leave(move || {
                refresh_servers.take();
            });
        }
        let about = adw::PreferencesGroup::new();
        about.add(&self.name_row(
            &account,
            t("accounts.fields.accountName"),
            "display_name",
            "account.setName",
        ));
        if mail {
            about.add(&self.name_row(
                &account,
                t("settings.account.senderName"),
                "sender_name",
                "account.setSenderName",
            ));
        }
        if self.core.offers("account.setAvatar") {
            about.add(&self.picture_row(&account));
        }
        about.add(&self.color_row(&account));
        page.add(&about);

        if mail {
            page.add(&self.signature_group(dialog, &account));
            page.add(&self.alias_group(id));
            let refill = servers_filled.take().unwrap_or_else(|| Rc::new(|| {}));
            if self.core.offers("account.setComposeDefaults") {
                let (group, fill) = self.compose_defaults_group(dialog, id);
                page.add(&group);
                dialog.on_accounts_refresh(Rc::new(move || {
                    refill();
                    fill();
                }));
            } else {
                dialog.on_accounts_refresh(refill);
            }
            if self.core.offers("pgp.account.state") {
                page.add(&self.encryption_group(&account));
            }
        }

        let how = adw::PreferencesGroup::new();
        how.add(&self.switch_row(
            &account,
            t("settings.account.showInUnifiedInbox"),
            "",
            "included_in_unified",
            "account.setUnified",
            false,
        ));
        if id != "local" {
            how.add(&self.switch_row(
                &account,
                t("settings.sections.notifications"),
                "",
                "muted",
                "account.setMuted",
                true,
            ));
            if self.core.offers("account.setPaused") {
                how.add(&self.switch_row(
                    &account,
                    t("settings.pollInterval"),
                    "",
                    "paused",
                    "account.setPaused",
                    true,
                ));
            }
        }
        if !feeds {
            how.add(&self.switch_row(
                &account,
                t("settings.account.loadRemoteImages"),
                t("settings.account.loadRemoteImagesHint"),
                "load_remote_images",
                "account.setImages",
                false,
            ));
        }
        if mail {
            how.add(&self.sent_copy_row(&account));
            how.add(&self.invite_calendar_row(&account));
        }
        page.add(&how);
        if !feeds {
            page.add(&self.look_group(&account));
        }
        if mail {
            page.add(&normal_servers);
            if self.core.offers("account.setProxy") {
                page.add(&self.account_proxy_group(&account));
                if let Some(notice) = self.key_file_notice() {
                    let kept = adw::PreferencesGroup::new();
                    kept.add(&notice);
                    page.add(&kept);
                }
            }
            if self.core.offers("account.setCertPin") {
                page.add(&cert_group);
            }
        }
        if feeds {
            page.add(&self.feeds_group(&account));
        }
        if id == "local" {
            page.add(&self.local_group());
        }

        {
            let end = adw::PreferencesGroup::new();
            let remove = adw::ButtonRow::builder()
                .title(if id == "local" {
                    t("accounts.local.removeConfirm")
                } else {
                    t("settings.account.removeAccount")
                })
                .build();
            remove.add_css_class("destructive-action");
            let (w, asking, id) = (Rc::downgrade(self), dialog.downgrade(), id.to_string());
            remove.connect_activated(move |_| {
                if let (Some(w), Some(dialog)) = (w.upgrade(), asking.upgrade()) {
                    w.remove_account(&dialog, &id);
                }
            });
            end.add(&remove);
            page.add(&end);
        }

        Some(page)
    }

    /// A name of the account, changed with the row's own button or Enter.
    fn name_row(
        self: &Rc<Self>,
        account: &Value,
        title: &str,
        key: &'static str,
        method: &'static str,
    ) -> adw::EntryRow {
        let row = adw::EntryRow::builder()
            .title(title)
            .text(str_of(account, key))
            .show_apply_button(true)
            .build();
        let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
        row.connect_apply(move |row| {
            let Some(w) = w.upgrade() else { return };
            let name = row.text().trim().to_string();
            let old = w.account(&id).map(|now| str_of(&now, key));
            // An account needs a name to be told by.
            if name.is_empty() && key == "display_name" {
                row.set_text(&old.unwrap_or_default());
                return;
            }
            let (row, params) = (row.clone(), json!({ "id": id, "name": &name }));
            glib::spawn_future_local(async move {
                if !w.set_account(method, params).await {
                    row.set_text(&old.unwrap_or_default());
                    return;
                }
                // The page is named after the account.
                let page = row
                    .ancestor(adw::NavigationPage::static_type())
                    .and_downcast::<adw::NavigationPage>();
                if key == "display_name"
                    && let Some(page) = page
                {
                    page.set_title(&name);
                }
            });
        });
        row
    }

    /// A switch for one of the account's settings; `inverted` when it is on
    /// for the setting being off.
    pub fn switch_row(
        self: &Rc<Self>,
        account: &Value,
        title: &str,
        subtitle: &str,
        key: &str,
        method: &'static str,
        inverted: bool,
    ) -> adw::SwitchRow {
        let on = account[key].as_bool().unwrap_or(false) != inverted;
        let row = adw::SwitchRow::builder()
            .title(title)
            .subtitle(subtitle)
            .active(on)
            .build();
        let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
        let putting_back = Rc::new(Cell::new(false));
        row.connect_active_notify(move |row| {
            if putting_back.get() {
                return;
            }
            let Some(w) = w.upgrade() else { return };
            let on = row.is_active();
            let params = json!({ "id": id, "enabled": on != inverted });
            let (row, putting_back) = (row.clone(), putting_back.clone());
            glib::spawn_future_local(async move {
                // One change at a time, so the last one stands.
                row.set_sensitive(false);
                if !w.set_account(method, params).await {
                    putting_back.set(true);
                    row.set_active(!on);
                    putting_back.set(false);
                }
                row.set_sensitive(true);
                w.reload_quiet();
            });
        });
        row
    }

    /// How the account signs, and its own signature.
    fn signature_group(
        self: &Rc<Self>,
        dialog: &SettingsDialog,
        account: &Value,
    ) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("composer.signature.menu"))
            .build();
        let own = signature::own_html(account);
        let mode = account["signature"]["mode"].as_str().unwrap_or("global");
        let names: Vec<&str> = SIGNING.iter().map(|(_, name)| name.t()).collect();
        let choice = adw::ComboRow::builder()
            .title(t("settings.sections.signature"))
            .model(&gtk::StringList::new(&names))
            .selected(
                SIGNING
                    .iter()
                    .position(|(known, _)| *known == mode)
                    .unwrap_or(0) as u32,
            )
            .build();
        group.add(&choice);

        let text = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(12)
            .bottom_margin(12)
            .left_margin(12)
            .right_margin(12)
            .accepts_tab(false)
            .build();
        text.add_css_class("compose-body");
        let rich = crate::rich::Rich::new(&text);
        let formatted = crate::drafts::has_formatting(&own);
        let read = crate::rich::from_html(&own).filter(|_| formatted);
        match &read {
            Some(lines) => text.buffer().set_text(&crate::rich::plain(lines)),
            None => text.buffer().set_text(&signature::to_text(&own)),
        }
        // One with more to it than the editor has is changed as text.
        rich.set_on(read.is_some() || !formatted);
        rich.show(read.as_deref().unwrap_or_default(), 0);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(110)
            .max_content_height(220)
            .propagate_natural_height(true)
            .child(&text)
            .build();
        let written_in = gtk::Box::new(gtk::Orientation::Vertical, 0);
        written_in.add_css_class("card");
        written_in.append(&rich.bar);
        written_in.append(&scroll);
        let save = gtk::Button::builder()
            .label(t("settings.signature.label"))
            .halign(gtk::Align::End)
            .sensitive(false)
            .build();
        save.add_css_class("suggested-action");
        let editor = gtk::Box::new(gtk::Orientation::Vertical, 12);
        editor.set_margin_top(12);
        if !rich.is_on() {
            let note = gtk::Label::builder()
                .label(t("gnome.account.signatureFormatting"))
                .wrap(true)
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .build();
            editor.append(&note);
        }
        editor.append(&written_in);
        editor.append(&save);
        editor.set_visible(mode == "custom");
        group.add(&editor);
        crate::forms::submit_on_shortcut(&editor, &save);

        // The signature as the editor has it now.
        let written = move |rich: &crate::rich::Rich| {
            let lines = rich.lines();
            if rich.is_on() && crate::rich::is_formatted(&lines) {
                crate::rich::to_html(&lines)
            } else {
                signature::to_html(&crate::rich::plain(&lines))
            }
        };
        // What is stored now, and how the editor would write that, to tell a
        // change by.
        let stored = Rc::new(RefCell::new(own));
        let begun = Rc::new(RefCell::new(written(&rich)));
        let changed = {
            let (begun, saving) = (begun.clone(), save.downgrade());
            let rich = Rc::downgrade(&rich);
            move || {
                if let (Some(rich), Some(saving)) = (rich.upgrade(), saving.upgrade()) {
                    saving.set_sensitive(written(&rich) != *begun.borrow());
                }
            }
        };
        rich.connect_changed(changed.clone());
        text.buffer().connect_changed(move |_| changed());

        let store = {
            let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
            let (stored, begun, save) = (stored.clone(), begun.clone(), save.downgrade());
            let choice = choice.downgrade();
            Rc::new(move || {
                let (Some(w), Some(choice)) = (w.upgrade(), choice.upgrade()) else {
                    return;
                };
                let now = written(&rich);
                // Stored as it is unless it was changed here.
                let html = if now == *begun.borrow() {
                    stored.borrow().clone()
                } else {
                    now.clone()
                };
                let mode = SIGNING[choice.selected() as usize].0;
                let params = json!({
                    "id": id,
                    "signature": { "mode": mode, "html": html },
                });
                let (stored, begun, save) = (stored.clone(), begun.clone(), save.clone());
                glib::spawn_future_local(async move {
                    if w.set_account("account.setSignature", params).await {
                        stored.replace(html);
                        begun.replace(now);
                        if let Some(save) = save.upgrade() {
                            save.set_sensitive(false);
                        }
                    }
                });
            })
        };
        let (storing, shown) = (store.clone(), editor.clone());
        choice.connect_selected_notify(move |choice| {
            shown.set_visible(SIGNING[choice.selected() as usize].0 == "custom");
            storing();
        });
        let storing = store.clone();
        save.connect_clicked(move |_| storing());
        // Left without pressing Save, the text is kept all the same. Using
        // on_page_leave avoids saving on resize when the split view collapses.
        let (unsaved, choice_weak) = (save.downgrade(), choice.downgrade());
        dialog.on_page_leave(move || {
            let is_custom = choice_weak
                .upgrade()
                .is_some_and(|c| SIGNING[c.selected() as usize].0 == "custom");
            if is_custom && unsaved.upgrade().is_some_and(|save| save.is_sensitive()) {
                store();
            }
        });
        group
    }

    /// An alias's name, and the server its mail goes out through: the
    /// account's, another account's, or one of its own.
    fn edit_alias(
        self: &Rc<Self>,
        id: &str,
        aliases: &[Value],
        at: usize,
        changed: impl Fn() + 'static,
    ) {
        let alias = aliases[at].clone();
        let email = str_of(&alias, "email");
        let name = adw::EntryRow::builder()
            .title(t("settings.account.aliasNamePlaceholder"))
            .text(str_of(&alias, "name"))
            .build();
        let others: Vec<(String, String)> = self
            .accounts
            .borrow()
            .iter()
            .filter(|other| str_of(other, "id") != id && can_send(other))
            .map(|other| (str_of(other, "id"), str_of(other, "email")))
            .collect();
        let mut choices = vec![t("settings.account.aliasSendViaSelf")];
        choices.extend(others.iter().map(|(_, email)| email.as_str()));
        let saved = alias["smtp"].clone();
        let own = choices.len();
        if saved.is_object() || self.core.offers("account.setAliasSmtp") {
            choices.push(t("settings.account.aliasSendViaSmtp"));
        }
        let picked = if saved.is_object() {
            own
        } else {
            let via = str_of(&alias, "send_via");
            others
                .iter()
                .position(|(other, _)| *other == via)
                .map_or(0, |at| at + 1)
        };
        let route = adw::ComboRow::builder()
            .title(t("settings.account.aliasSendVia"))
            .model(&gtk::StringList::new(&choices))
            .selected(picked as u32)
            .build();
        let group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(&email))
            .build();
        group.add(&name);
        group.add(&route);

        let server = crate::accounts::Server::new(t("accounts.fields.smtpHost"), 587);
        let user = adw::EntryRow::builder()
            .title(t("accounts.fields.username"))
            .text(&email)
            .build();
        let password = adw::PasswordEntryRow::builder()
            .title(t("accounts.fields.password"))
            .build();
        // The port's usual one, until it is chosen.
        let security = adw::ComboRow::builder()
            .title(t("accounts.fields.smtpSecurity"))
            .model(&gtk::StringList::new(&[
                "TLS",
                "STARTTLS",
                t("accounts.security.none"),
            ]))
            .selected(1)
            .build();
        if saved.is_object() {
            server.fill(&saved["host"], &saved["port"], &saved["security"]);
            let kept = str_of(&saved, "security");
            let kept = SECURITIES.iter().position(|known| *known == kept);
            security.set_selected(kept.unwrap_or_default() as u32);
            // One saved without a login stays without.
            user.set_text(&str_of(&saved, "user"));
            password.set_title(t("accounts.fields.passwordUnchanged"));
        }
        let servers = adw::PreferencesGroup::builder()
            .title(t("settings.calendars.server"))
            .description(t("settings.account.aliasServerHint"))
            .visible(picked == own)
            .build();
        servers.add(&server.host);
        servers.add(&server.port);
        servers.add(&security);
        servers.add(&user);
        servers.add(&password);
        if !saved.is_object() {
            let (following, following_port) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(false)));
            let (still, setting) = (following.clone(), following_port.clone());
            security.connect_selected_notify(move |_| {
                if !setting.get() {
                    still.set(false);
                }
            });
            let follower = security.downgrade();
            server.port.connect_value_notify(move |port| {
                let Some(security) = follower.upgrade().filter(|_| following.get()) else {
                    return;
                };
                following_port.set(true);
                security.set_selected(match crate::accounts::security(port.value() as u16, None) {
                    (true, _) => 0,
                    (_, true) => 1,
                    _ => 2,
                });
                following_port.set(false);
            });
        }
        let shown = servers.downgrade();
        route.connect_selected_notify(move |route| {
            if let Some(servers) = shown.upgrade() {
                servers.set_visible(route.selected() as usize == own);
            }
        });

        let (w, id, aliases) = (self.clone(), id.to_string(), aliases.to_vec());
        let changed = Rc::new(changed);
        let send = move || {
            let picked = route.selected() as usize;
            let mut aliases = aliases.clone();
            let via = picked.checked_sub(1).and_then(|at| others.get(at));
            let had_server = saved.is_object();
            aliases[at] = alias_set(&aliases[at], &name.text(), via.map(|(id, _)| id.as_str()));
            let smtp = (picked == own).then(|| {
                let (host, port, ..) = server.settings();
                let security = SECURITIES.get(security.selected() as usize);
                json!({
                    "host": host,
                    "port": port,
                    "security": security,
                    "user": user.text().trim(),
                })
            });
            let password = password.text().to_string();
            let (w, id, email, changed) = (w.clone(), id.clone(), email.clone(), changed.clone());
            async move {
                if smtp.as_ref().is_some_and(|smtp| smtp["host"] == "") {
                    return Err(fill_in("profiles.serverAddress"));
                }
                // Its own server first: a sign-in that fails changes nothing.
                if smtp.is_some() || had_server {
                    let params = json!({
                        "id": id,
                        "email": email,
                        "smtp": smtp,
                        "password": password,
                    });
                    w.core.call("account.setAliasSmtp", params).await?;
                    match smtp {
                        Some(smtp) => aliases[at]["smtp"] = smtp,
                        None => {
                            if let Some(alias) = aliases[at].as_object_mut() {
                                alias.remove("smtp");
                            }
                        }
                    }
                }
                let params = json!({ "id": id, "aliases": aliases });
                let result = w.core.call("account.setAliases", params).await;
                w.read_accounts().await;
                changed();
                result.map(|_| ())
            }
        };
        let (dialog, _) = crate::feeds::form(
            t("settings.account.addAlias"),
            t("buttons.save"),
            &[&group, &servers],
            send,
        );
        // Room for the server's fields, which may show only later.
        dialog.set_content_height(620);
        dialog.present(Some(&self.front()));
    }

    /// The account's other addresses to send from.
    fn alias_group(self: &Rc<Self>, id: &str) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.account.aliases"))
            .description(t("settings.account.addAliasHint"))
            .build();
        let rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
        type Fill = RefCell<Option<Rc<dyn Fn()>>>;
        let fill: Rc<Fill> = Rc::default();
        let refill = {
            let (w, id, group) = (Rc::downgrade(self), id.to_string(), group.downgrade());
            let again = Rc::downgrade(&fill);
            Rc::new(move || {
                let (Some(w), Some(group)) = (w.upgrade(), group.upgrade()) else {
                    return;
                };
                for row in rows.take() {
                    group.remove(&row);
                }
                let Some(account) = w.account(&id) else {
                    return;
                };
                // Change the list, then draw what the core made of it.
                let set = {
                    let (w, id, again) = (Rc::downgrade(&w), id.clone(), again.clone());
                    Rc::new(move |aliases: Vec<Value>| {
                        let Some(w) = w.upgrade() else { return };
                        let params = json!({ "id": id, "aliases": aliases });
                        let again = again.clone();
                        glib::spawn_future_local(async move {
                            w.set_account("account.setAliases", params).await;
                            let fill = again.upgrade().and_then(|fill| fill.borrow().clone());
                            if let Some(fill) = fill {
                                fill();
                            }
                        });
                    })
                };
                let aliases = account["aliases"].as_array().cloned().unwrap_or_default();
                let mut drawn = Vec::new();
                for (at, alias) in aliases.iter().enumerate() {
                    let sent = through(alias, &w.accounts.borrow());
                    let mut about = vec![str_of(alias, "name")];
                    about.extend(
                        sent.map(|sent| tf("composer.fields.sendsVia", &[("account", &sent)])),
                    );
                    about.retain(|part| !part.is_empty());
                    let row = adw::ActionRow::builder()
                        .title(str_of(alias, "email"))
                        .subtitle(about.join(" · "))
                        .use_markup(false)
                        .activatable(true)
                        .build();
                    let (editing, of, all, again) = (
                        Rc::downgrade(&w),
                        id.clone(),
                        aliases.clone(),
                        again.clone(),
                    );
                    row.connect_activated(move |_| {
                        if let Some(w) = editing.upgrade() {
                            let again = again.clone();
                            w.edit_alias(&of, &all, at, move || {
                                let fill = again.upgrade().and_then(|fill| fill.borrow().clone());
                                if let Some(fill) = fill {
                                    fill();
                                }
                            });
                        }
                    });
                    let remove = gtk::Button::builder()
                        .icon_name("user-trash-symbolic")
                        .tooltip_text(t("settings.account.removeAlias"))
                        .valign(gtk::Align::Center)
                        .css_classes(["flat"])
                        .build();
                    let (set, mut left) = (set.clone(), aliases.clone());
                    left.remove(at);
                    remove.connect_clicked(move |button| {
                        button.set_sensitive(false);
                        set(left.clone());
                    });
                    row.add_suffix(&remove);
                    group.add(&row);
                    drawn.push(row.upcast::<gtk::Widget>());
                }
                let add = adw::ExpanderRow::builder()
                    .title(t("settings.account.addAlias"))
                    .build();
                let email = adw::EntryRow::builder()
                    .title(t("accounts.fields.emailAddress"))
                    .input_purpose(gtk::InputPurpose::Email)
                    .build();
                let name = adw::EntryRow::builder()
                    .title(t("settings.account.aliasNamePlaceholder"))
                    .build();
                let done = adw::ButtonRow::builder()
                    .title(t("common.add"))
                    .sensitive(false)
                    .build();
                let ready = done.clone();
                email.connect_changed(move |email| ready.set_sensitive(is_address(&email.text())));
                let (typed, named) = (email.downgrade(), name.downgrade());
                let w = Rc::downgrade(&w);
                let submit = Rc::new(move || {
                    let (Some(typed), Some(named)) = (typed.upgrade(), named.upgrade()) else {
                        return;
                    };
                    let email = typed.text().trim().to_string();
                    if !is_address(&email) {
                        return;
                    }
                    match with_alias(&account, &named.text(), &email) {
                        Some(aliases) => set(aliases),
                        None => {
                            if let Some(w) = w.upgrade() {
                                let by = str_of(&account, "email");
                                w.say_in_front(&tf("shortcuts.conflict", &[("name", &by)]));
                            }
                        }
                    }
                });
                let on_done = submit.clone();
                done.connect_activated(move |_| on_done());
                for entry in [&email, &name] {
                    let on_enter = submit.clone();
                    entry.connect_entry_activated(move |_| on_enter());
                    add.add_row(entry);
                }
                add.add_row(&done);
                group.add(&add);
                drawn.push(add.upcast());
                rows.replace(drawn);
            })
        };
        fill.replace(Some(refill.clone()));
        refill();
        // Kept for as long as the group is.
        group.connect_destroy(move |_| drop(fill.take()));
        group
    }

    fn remove_account(self: &Rc<Self>, dialog: &SettingsDialog, id: &str) {
        let Some(account) = self.account(id) else {
            return;
        };
        let name = str_of(&account, "display_name");
        let kept = if id == "local" {
            t("accounts.local.removeMessage")
        } else if is_feeds(&account) {
            t("settings.account.removeFeedsHint")
        } else if self.server().is_some() {
            t("settings.account.removeFromServerHint")
        } else {
            t("settings.account.removeMailHint")
        };
        let (w, dialog, id) = (self.clone(), dialog.clone(), id.to_string());
        glib::spawn_future_local(async move {
            let how = w.ask_removal(&dialog, &account).await;
            let going = match &how {
                Removal::Here => {
                    let title = tf("sync.removeDevice.title", &[("name", &name)]);
                    crate::ask::confirm(
                        dialog.as_dialog(),
                        &title,
                        kept,
                        t("sync.removeDevice.action"),
                        true,
                    )
                    .await
                }
                Removal::Everywhere | Removal::OnlyHere(_) => true,
                Removal::Canceled => false,
            };
            if !going {
                return;
            }
            // Mail being written from it couldn't be saved or sent after.
            if w.writes_from(&id) {
                w.say_in_front(t("gnome.account.finishWritingFirst"));
                return;
            }
            if let Removal::OnlyHere(choices) = how
                && let Err(err) = w
                    .core
                    .call("sync.set_choices", json!({ "choices": choices }))
                    .await
            {
                return w.say_in_front(&because(t("accounts.toast.failedToRemove"), &err));
            }
            // One on a server is none of those assistants here may use.
            if w.server().is_none()
                && let Err(err) = w.ungrant_account(&id)
            {
                return w.say_in_front(&because(t("accounts.toast.failedToRemove"), &err));
            }
            match w
                .core
                .call("account.remove", json!({ "account": id }))
                .await
            {
                Ok(_) => {
                    dialog.leave_if_showing(&format!("account:{id}"));
                    w.close_tabs_of(&id);
                    w.say_in_front(t("accounts.toast.accountRemoved"));
                    w.leave_account(&id);
                    w.load_accounts();
                }
                Err(err) => w.say_in_front(&because(t("accounts.toast.failedToRemove"), &err)),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alias_says_what_it_sends_through() {
        let accounts = [json!({ "id": "work", "email": "ann@work.example" })];
        let alias = json!({ "email": "sales@example.com", "name": "Sales" });
        assert_eq!(through(&alias, &accounts), None);
        let linked = alias_set(&alias, " Desk ", Some("work"));
        assert_eq!(linked["name"], "Desk");
        assert_eq!(through(&linked, &accounts), Some("ann@work.example".into()));
        assert_eq!(alias_set(&linked, "Sales", None), alias);
        let mut own = linked;
        own["smtp"] = json!({ "host": "smtp.example.com", "port": 587 });
        assert_eq!(through(&own, &accounts), Some("smtp.example.com".into()));
    }

    #[test]
    fn an_alias_needs_an_address() {
        assert!(is_address(" sales@example.com "));
        for text in [
            "",
            "sales",
            "@example.com",
            "sales@",
            "a b@example.com",
            "Ann <a@b.c>",
            "a@b@c",
        ] {
            assert!(!is_address(text), "{text}");
        }
    }

    #[test]
    fn an_address_is_added_once() {
        let account = json!({
            "email": "ann@example.com",
            "aliases": [{ "email": "sales@example.com", "send_via": "other@example.com" }],
        });
        assert_eq!(with_alias(&account, "", "ANN@example.com"), None);
        assert_eq!(with_alias(&account, "", "Sales@example.com"), None);
        let aliases = with_alias(&account, " Desk ", " desk@example.com ").unwrap();
        // How the others send is kept.
        assert_eq!(aliases[0]["send_via"], "other@example.com");
        assert_eq!(
            aliases[1],
            json!({ "email": "desk@example.com", "name": "Desk" })
        );
    }
}
