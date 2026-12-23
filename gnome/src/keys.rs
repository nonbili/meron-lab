//! OpenPGP keys: an account's own, made or brought along, exported and
//! deleted; and checking that someone else's key is theirs, or finding it
//! online, as in Meron. Passphrases pass through and are never kept.

use super::{Window, ask, str_of};
use adw::prelude::*;
use base64::Engine as _;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// The shortest passphrase an exported secret key takes.
const SHORTEST: usize = 8;

/// A fingerprint's hex digits, the form two are compared in.
fn bare(fingerprint: &str) -> String {
    fingerprint
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect::<String>()
        .to_uppercase()
}

/// A fingerprint in groups of four, the way people read them aloud.
pub fn grouped(fingerprint: &str) -> String {
    bare(fingerprint)
        .as_bytes()
        .chunks(4)
        .map(|group| String::from_utf8_lossy(group).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether what was pasted is the key's whole fingerprint.
fn matches(pasted: &str, fingerprint: &str) -> bool {
    let pasted = bare(pasted);
    pasted.len() >= 32 && pasted == bare(fingerprint)
}

/// Whom a key says it belongs to.
pub fn owner(key: &Value) -> String {
    for list in ["user_ids", "emails"] {
        if let Some(first) = key[list][0].as_str().filter(|first| !first.is_empty()) {
            return first.to_string();
        }
    }
    grouped(&str_of(key, "fingerprint"))
}

/// Why a key can't be used.
pub fn unusable(key: &Value) -> Option<&'static str> {
    Some(match key["unusable"].as_str()? {
        "revoked" => "This key was revoked",
        "expired" => "This key has expired",
        "no_encryption_key" => "This key can't encrypt",
        "secret_on_card" => "This key is on a security key",
        _ => "This key isn't valid",
    })
}

/// The account's addresses that none of its keys lists.
fn uncovered(account: &Value, state: &Value) -> Vec<String> {
    let mut listed: Vec<String> = Vec::new();
    let mut list = |addresses: &Value| {
        for address in addresses.as_array().into_iter().flatten() {
            listed.push(address.as_str().unwrap_or_default().trim().to_lowercase());
        }
    };
    list(&state["key"]["emails"]);
    for used in state["used_for"]
        .as_object()
        .into_iter()
        .flat_map(|used| used.values())
    {
        list(used);
    }
    let aliases = account["aliases"].as_array().into_iter().flatten();
    std::iter::once(str_of(account, "email"))
        .chain(aliases.map(|alias| str_of(alias, "email")))
        .filter(|address| address.contains('@') && !listed.contains(&address.trim().to_lowercase()))
        .collect()
}

pub fn copy_button(text: &str, tooltip: &str) -> gtk::Button {
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let text = text.to_string();
    copy.connect_clicked(move |copy| copy.clipboard().set_text(&text));
    copy
}

/// A key's fingerprint, to read out or copy.
pub fn print_row(title: &str, fingerprint: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(grouped(fingerprint))
        .use_markup(false)
        .css_classes(["property"])
        .build();
    row.add_suffix(&copy_button(&grouped(fingerprint), "Copy Fingerprint"));
    row
}

/// Draw a group's rows anew. The focus goes along, to the row in the same
/// place: left to a row that goes, it would jump to the top of the page, and
/// the page with it.
pub fn swap_rows(group: &adw::PreferencesGroup, old: Vec<gtk::Widget>, new: &[gtk::Widget]) {
    let focused = old
        .iter()
        .position(|row| row.has_focus() || row.focus_child().is_some());
    for row in new {
        group.add(row);
    }
    if let Some(row) = focused.and_then(|at| new.get(at).or(new.last())) {
        row.grab_focus();
    }
    for row in old {
        group.remove(&row);
    }
}

type Watch = Rc<dyn Fn()>;

/// Who hears when keys change.
#[derive(Default)]
pub struct Watches(RefCell<Vec<Weak<dyn Fn()>>>);

/// An account's encryption settings, drawn again as its keys change.
struct OwnKey {
    w: Weak<Window>,
    account: String,
    group: glib::WeakRef<adw::PreferencesGroup>,
    rows: RefCell<Vec<gtk::Widget>>,
}

impl Window {
    /// Tell `watch` when keys change, for as long as its owner keeps it.
    pub fn watch_keys(&self, watch: &Watch) {
        let mut watches = self.key_watches.0.borrow_mut();
        watches.retain(|old| old.strong_count() > 0);
        watches.push(Rc::downgrade(watch));
    }

    /// A key was added, verified or removed: what shows or uses them looks
    /// again.
    pub fn keys_changed(&self) {
        let watches: Vec<Watch> = self
            .key_watches
            .0
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        for watch in watches {
            watch();
        }
    }

    // feature: pgp.enable
    /// Turn encryption on for `account`, with a new key or one the user has.
    pub fn set_up_encryption(self: &Rc<Self>, account: &str) {
        let (w, id) = (self.clone(), account.to_string());
        glib::spawn_future_local(async move {
            let Some(account) = w.account(&id) else {
                return;
            };
            let email = str_of(&account, "email");
            let aliases: Vec<String> = account["aliases"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|alias| str_of(alias, "email"))
                .collect();
            let mut body = format!(
                "Do you already have an OpenPGP key for {email}?\n\nEncrypted mail can only be \
                 read where this key is. Your phone, webmail or other apps can't read it until \
                 you add the key there. If another app has a key for this address already, use \
                 that one."
            );
            if !aliases.is_empty() {
                body.push_str(&format!(
                    "\n\nA new key also lists {}, for everyone who gets it to see.",
                    aliases.join(", ")
                ));
            }
            let ask = adw::AlertDialog::new(Some("Turn On Encryption"), Some(&body));
            ask.add_responses(&[
                ("new", "Create a _New Key"),
                ("own", "_Use My Existing Key…"),
                ("cancel", "_Cancel"),
            ]);
            ask.set_response_appearance("new", adw::ResponseAppearance::Suggested);
            ask.set_close_response("cancel");
            ask.set_prefer_wide_layout(false);
            match ask.choose_future(Some(&w.front())).await.as_str() {
                "new" => {
                    let params = json!({ "account": id });
                    match w.core.call("pgp.account.create", params).await {
                        Ok(_) => {
                            w.keys_changed();
                            w.say_in_front("Encryption is on");
                        }
                        Err(err) => w.say_in_front(&format!("Couldn't create a key: {err}")),
                    }
                }
                "own" => w.import_own_key(&id, false).await,
                _ => {}
            }
        });
    }

    // feature: pgp.keys
    /// Use a key from a file for `account`; with `add`, beside the one it
    /// has, for another of its addresses.
    async fn import_own_key(self: &Rc<Self>, account: &str, add: bool) {
        let Some(path) = ask::open_file(&self.window, "Choose Your OpenPGP Key", "", &[]).await
        else {
            return;
        };
        let data = match ask::read_bytes(&path).await {
            Ok(data) => base64::engine::general_purpose::STANDARD.encode(data),
            Err(err) => return self.say_in_front(&format!("Couldn't read the file: {err}")),
        };
        let mut params = json!({ "account": account, "data_b64": data, "add": add });
        let mut tried = false;
        loop {
            let answer = match self
                .core
                .call("pgp.account.importKey", params.clone())
                .await
            {
                Ok(answer) => answer["result"].clone(),
                Err(err) => return self.say_in_front(&format!("Couldn't use the key: {err}")),
            };
            let front = self.front();
            let said = match answer["status"].as_str().unwrap_or_default() {
                "imported" => {
                    self.keys_changed();
                    if add {
                        "Key added".to_string()
                    } else if answer["address_matches"] == false {
                        "Encryption is on, but the key doesn't list this address: others may \
                         not find it"
                            .to_string()
                    } else {
                        "Encryption is on".to_string()
                    }
                }
                "choose" => {
                    let keys = answer["keys"].as_array().cloned().unwrap_or_default();
                    let names: Vec<String> = keys.iter().map(owner).collect();
                    let picked = ask::choose(
                        &front,
                        "Which Key Is Yours?",
                        "This file has more than one.",
                        &names,
                        None,
                        "Use Key",
                    )
                    .await;
                    let Some(key) = picked.and_then(|at| keys.get(at)) else {
                        return;
                    };
                    params["fingerprint"] = key["fingerprint"].clone();
                    continue;
                }
                "needs_passphrase" => {
                    let hint = if tried {
                        "That passphrase didn't open the key.".to_string()
                    } else {
                        format!(
                            "For {}. It is asked only now: afterwards the key is kept in Meron's \
                             encrypted storage.",
                            owner(&answer["key"])
                        )
                    };
                    let given = ask::secret(
                        &front,
                        "The Key's Passphrase",
                        &hint,
                        "Passphrase",
                        "Use Key",
                        false,
                    )
                    .await;
                    let Some(given) = given else { return };
                    tried = true;
                    params["passphrase"] = json!(given);
                    continue;
                }
                "needs_backup_code" => {
                    let hint = if answer["wrong"] == true {
                        "That code didn't open the backup."
                    } else {
                        "This file is a backup protected by the code shown when it was made."
                    };
                    let given = ask::text(&front, "Backup Code", hint, "Code", "", "Use Key").await;
                    let Some(given) = given else { return };
                    params["backup_code"] = json!(given);
                    continue;
                }
                "on_card" => "This key is on a security key, which can't be used here".into(),
                "no_secret_key" => {
                    "That file has no secret key. Export your key with its secret part.".into()
                }
                "no_matching_address" => {
                    "This key lists none of this account's addresses. Add its address as an \
                     alias first."
                        .into()
                }
                "in_other_account" => "Another account uses this key already".into(),
                other => format!("Couldn't use the key: {other}"),
            };
            return self.say_in_front(&said);
        }
    }

    pub fn encryption_group(self: &Rc<Self>, account: &Value) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Encryption")
            .description("Mail with people who also use OpenPGP can only be read by them and you")
            .build();
        let own = Rc::new(OwnKey {
            w: Rc::downgrade(self),
            account: str_of(account, "id"),
            group: group.downgrade(),
            rows: RefCell::default(),
        });
        own.load();
        let watch: Watch = Rc::new(move || own.load());
        self.watch_keys(&watch);
        // Kept for as long as the group is.
        group.connect_destroy(move |_| {
            let _ = &watch;
        });
        group
    }

    fn say_failed(&self, what: &str, result: Result<Value, String>) -> bool {
        match result {
            Ok(_) => true,
            Err(err) => {
                self.say_in_front(&format!("{what}: {err}"));
                false
            }
        }
    }

    async fn export_key(self: &Rc<Self>, account: &Value, secret: bool) {
        let mut params = json!({ "account": account["id"] });
        let method = if secret {
            let hint = "Anyone who has the file and its passphrase can read your encrypted mail \
                        and sign as you. Keep both safe, and don't send them by email.";
            let title = "Export Your Secret Key";
            let Some(given) = ask::new_passphrase(&self.front(), title, hint, "Export…").await
            else {
                return;
            };
            if given.chars().count() < SHORTEST {
                return self.say_in_front(&format!(
                    "Use a passphrase of at least {SHORTEST} characters"
                ));
            }
            params["passphrase"] = json!(given);
            "pgp.account.exportSecret"
        } else {
            "pgp.account.exportPublic"
        };
        let armored = match self.core.call(method, params).await {
            Ok(answer) => str_of(&answer, "armored"),
            Err(err) => return self.say_in_front(&format!("Couldn't export the key: {err}")),
        };
        let kind = if secret { "secret" } else { "public" };
        let name = ask::file_name(&format!("{}-{kind}", str_of(account, "email")), "asc");
        let Some(path) = ask::save_as(&self.window, "Export Key", &name).await else {
            return;
        };
        match ask::write_file(&path, armored.into_bytes(), secret).await {
            Ok(()) => self.say_in_front("Key exported"),
            Err(err) => self.say_in_front(&format!("Couldn't save the file: {err}")),
        }
    }

    // feature: pgp.peers
    /// Compare the key of `addr` with its owner's, and mark it verified.
    /// `account`'s own fingerprint is shown too, for them to compare.
    pub fn verify_key(self: &Rc<Self>, addr: &str, name: &str, fingerprint: &str, account: &str) {
        let (w, addr, name) = (self.clone(), addr.to_string(), name.to_string());
        let (fingerprint, account) = (fingerprint.to_string(), account.to_string());
        glib::spawn_future_local(async move {
            let own = if account.is_empty() {
                String::new()
            } else {
                w.core
                    .call("pgp.account.state", json!({ "account": account }))
                    .await
                    .map(|state| str_of(&state["key"], "fingerprint"))
                    .unwrap_or_default()
            };
            let prints = adw::PreferencesGroup::builder()
                .description(glib::markup_escape_text(&format!(
                    "Compare these with {name} in person, on a call, or over a messenger you \
                     already trust. Don't use a reply to this mail: if the mail is forged, so is \
                     the reply."
                )))
                .build();
            prints.add(&print_row(&format!("{name}'s Fingerprint"), &fingerprint));
            if !own.is_empty() {
                prints.add(&print_row("Your Fingerprint", &own));
            }
            let compared = adw::SwitchRow::builder()
                .title("I Compared Them, and They Match")
                .build();
            let pasted = adw::EntryRow::builder()
                .title("Or Paste the Fingerprint They Sent You")
                .build();
            let how = adw::PreferencesGroup::new();
            how.add(&compared);
            how.add(&pasted);
            let (sending, wanted, switch, entry) = (
                w.clone(),
                fingerprint.clone(),
                compared.clone(),
                pasted.clone(),
            );
            let (dialog, done) = crate::feeds::form(
                "Verify Key",
                "Mark as Verified",
                &[&prints, &how],
                move || {
                    let given = entry.text().to_string();
                    let confirm = if given.trim().is_empty() {
                        wanted.clone()
                    } else {
                        given
                    };
                    let agreed = switch.is_active() || matches(&confirm, &wanted);
                    let (w, addr, name, wanted) =
                        (sending.clone(), addr.clone(), name.clone(), wanted.clone());
                    async move {
                        if !agreed {
                            return Err(String::new());
                        }
                        let params = json!({
                            "addr": addr,
                            "fingerprint": wanted,
                            "confirm": confirm,
                            "verified": true,
                        });
                        w.core.call("pgp.peers.setVerified", params).await?;
                        w.keys_changed();
                        w.say_in_front(&format!("{name}'s key is verified"));
                        Ok(())
                    }
                },
            );
            crate::forms::submit_on_shortcut(&dialog, &done);
            let check = {
                let (switch, entry, done) =
                    (compared.downgrade(), pasted.downgrade(), done.downgrade());
                move || {
                    let (Some(switch), Some(entry), Some(done)) =
                        (switch.upgrade(), entry.upgrade(), done.upgrade())
                    else {
                        return;
                    };
                    let given = entry.text();
                    let right = matches(&given, &fingerprint);
                    // A few characters are someone still typing.
                    let wrong = !right && given.trim().chars().count() >= 8;
                    entry.remove_css_class("error");
                    entry.remove_css_class("success");
                    let title = if right {
                        entry.add_css_class("success");
                        "It Matches"
                    } else if wrong && !own.is_empty() && matches(&given, &own) {
                        entry.add_css_class("error");
                        "That's Your Own Fingerprint"
                    } else if wrong {
                        entry.add_css_class("error");
                        "It Doesn't Match: Don't Verify This Key"
                    } else {
                        "Or Paste the Fingerprint They Sent You"
                    };
                    entry.set_title(title);
                    switch.set_sensitive(!wrong);
                    done.set_sensitive(!wrong && (right || switch.is_active()));
                }
            };
            check();
            let check = Rc::new(check);
            let on_text = check.clone();
            pasted.connect_changed(move |_| on_text());
            compared.connect_active_notify(move |_| check());
            dialog.present(Some(&w.front()));
        });
    }

    // feature: pgp.lookup
    /// Look for the keys of `addresses` online. Only ever because the user
    /// asked: the servers learn whom they write to.
    pub fn look_up_keys(self: &Rc<Self>, addresses: &[String]) {
        let page = adw::PreferencesPage::builder()
            .description(
                "Looking up a key tells these servers which address you're writing to. Keys \
                 added here still have to be verified with their owner.",
            )
            .build();
        for address in addresses {
            let group = adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(address))
                .build();
            let wait = adw::ActionRow::builder().title("Searching…").build();
            wait.add_prefix(&adw::Spinner::new());
            group.add(&wait);
            page.add(&group);
            let (w, address, group) = (self.clone(), address.clone(), group.downgrade());
            glib::spawn_future_local(async move {
                let answer = w.core.call("pgp.lookup", json!({ "addr": address })).await;
                let Some(group) = group.upgrade() else { return };
                group.remove(&wait);
                match answer {
                    Ok(answer) => w.show_found(&group, &address, &answer),
                    Err(err) => group.add(&said("Couldn't look it up", &err)),
                }
            });
        }
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&page));
        adw::Dialog::builder()
            .title("Find Keys")
            .content_width(480)
            .content_height(420)
            .child(&view)
            .build()
            .present(Some(&self.front()));
    }

    fn show_found(self: &Rc<Self>, group: &adw::PreferencesGroup, address: &str, answer: &Value) {
        let names = |key: &str, field: &str| -> String {
            let list = answer[key].as_array().into_iter().flatten();
            let names: Vec<String> = list
                .map(|item| match item.as_str() {
                    Some(name) => name.to_string(),
                    None => str_of(item, field),
                })
                .collect();
            names.join(", ")
        };
        let found = answer["found"].as_array().cloned().unwrap_or_default();
        if found.is_empty() {
            group.add(&said("No key found", &names("searched", "")));
        }
        let added = Rc::new(Cell::new(false));
        for one in &found {
            let source = &one["source"];
            let from = if source["kind"] == "wkd" {
                "From their own mail domain".to_string()
            } else if one["verified"] == true {
                format!(
                    "From {}, which checked that the address belongs to this key",
                    source_name(source)
                )
            } else {
                format!(
                    "From {}, which doesn't check addresses: anyone could have uploaded it",
                    source_name(source)
                )
            };
            let fingerprint = str_of(&one["info"], "fingerprint");
            let row = adw::ActionRow::builder()
                .title(grouped(&fingerprint))
                .subtitle(&from)
                .use_markup(false)
                .build();
            let take = gtk::Button::builder()
                .label("Use This Key")
                .valign(gtk::Align::Center)
                .build();
            let (w, address, one, added) = (
                self.clone(),
                address.to_string(),
                one.clone(),
                added.clone(),
            );
            take.connect_clicked(move |take| {
                if added.replace(true) {
                    return;
                }
                take.set_sensitive(false);
                let (w, take, added) = (w.clone(), take.clone(), added.clone());
                let params = json!({
                    "addr": address,
                    "data_b64": one["data_b64"],
                    "source": one["source"]["kind"],
                });
                glib::spawn_future_local(async move {
                    match w.core.call("pgp.lookup.add", params).await {
                        Ok(_) => {
                            take.set_label("Added");
                            w.keys_changed();
                        }
                        Err(err) => {
                            added.set(false);
                            take.set_sensitive(true);
                            w.say_in_front(&err);
                        }
                    }
                });
            });
            row.add_suffix(&take);
            group.add(&row);
        }
        // What it told of keys known already.
        let updated = answer["updated"].as_array().cloned().unwrap_or_default();
        for key in &updated {
            group.add(&if key["unusable"] == "revoked" {
                said(
                    "Its owner revoked the key known so far",
                    "It is no longer used.",
                )
            } else {
                said("The key known so far was renewed or changed", &owner(key))
            });
        }
        if !updated.is_empty() {
            self.keys_changed();
        }
        let failed = names("failed", "source");
        if !failed.is_empty() {
            group.add(&said("Couldn't be reached", &failed));
        }
    }
}

/// Where a key was looked for, by name.
pub fn source_name(source: &Value) -> String {
    if source["kind"] == "wkd" {
        return "Their Mail Domain".into();
    }
    str_of(source, "url")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_string()
}

fn said(title: &str, more: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(more)
        .use_markup(false)
        .build()
}

impl OwnKey {
    fn load(self: &Rc<Self>) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            let params = json!({ "account": this.account });
            let state = w.core.call("pgp.account.state", params).await;
            let (Some(group), Some(account)) = (this.group.upgrade(), w.account(&this.account))
            else {
                return;
            };
            let rows = match &state {
                Ok(state) => this.draw(&account, state),
                Err(err) => vec![said("Couldn't be read", err).upcast()],
            };
            swap_rows(&group, this.rows.take(), &rows);
            this.rows.replace(rows);
        });
    }

    fn act(self: &Rc<Self>, row: &adw::ButtonRow, run: impl Fn(Rc<Window>, Rc<OwnKey>) + 'static) {
        let this = Rc::downgrade(self);
        row.connect_activated(move |_| {
            if let Some(this) = this.upgrade()
                && let Some(w) = this.w.upgrade()
            {
                run(w, this);
            }
        });
    }

    fn draw(self: &Rc<Self>, account: &Value, state: &Value) -> Vec<gtk::Widget> {
        let mut rows: Vec<gtk::Widget> = Vec::new();
        let enabled = state["enabled"] == true;
        let key = &state["key"];
        let has_key = key.is_object();
        let switch = adw::SwitchRow::builder()
            .title("Encrypt Mail")
            .active(enabled)
            .build();
        let this = Rc::downgrade(self);
        switch.connect_active_notify(move |switch| {
            if let Some(this) = this.upgrade() {
                this.turn(switch.is_active(), has_key);
            }
        });
        rows.push(switch.upcast());
        if has_key && enabled {
            let sign = adw::SwitchRow::builder()
                .title("Sign Unencrypted Mail")
                .subtitle(
                    "So recipients can check that it comes from you. You can switch it per \
                     message. Some mail apps show the signature as an attachment.",
                )
                .active(state["sign_plain"] == true)
                .build();
            let this = Rc::downgrade(self);
            sign.connect_active_notify(move |sign| {
                let Some(this) = this.upgrade() else { return };
                let on = sign.is_active();
                glib::spawn_future_local(async move {
                    let Some(w) = this.w.upgrade() else { return };
                    // feature: pgp.sign-plain
                    let params = json!({ "account": this.account, "sign": on });
                    let result = w.core.call("pgp.account.setSignPlain", params).await;
                    w.say_failed("Couldn't change it", result);
                    w.keys_changed();
                });
            });
            rows.push(sign.upcast());
        }
        if has_key {
            let more = adw::ExpanderRow::builder()
                .title("Your Key")
                .subtitle(grouped(&str_of(key, "fingerprint")))
                .build();
            more.add_suffix(&copy_button(
                &grouped(&str_of(key, "fingerprint")),
                "Copy Fingerprint",
            ));
            if let Some(why) = unusable(key) {
                more.add_row(&said(why, "Replace it to go on encrypting."));
            }
            let missing = uncovered(account, state);
            if !missing.is_empty() {
                more.add_row(&said(
                    "Addresses It Doesn't List",
                    &format!(
                        "{}. Some mail apps may not find the key for them.",
                        missing.join(", ")
                    ),
                ));
            }
            let button = |title: &str| {
                let row = adw::ButtonRow::builder().title(title).build();
                more.add_row(&row);
                row
            };
            for (title, secret) in [("Export Public Key…", false), ("Export Secret Key…", true)]
            {
                let account = account.clone();
                self.act(&button(title), move |w, _| {
                    let account = account.clone();
                    glib::spawn_future_local(async move {
                        w.export_key(&account, secret).await;
                    });
                });
            }
            self.act(&button("Replace Key…"), |w, this| {
                w.set_up_encryption(&this.account);
            });
            self.act(&button("Add a Key for Another Address…"), |w, this| {
                glib::spawn_future_local(async move {
                    w.import_own_key(&this.account, true).await;
                });
            });
            let delete = button("Delete Key…");
            delete.add_css_class("destructive-action");
            let fingerprint = str_of(key, "fingerprint");
            self.act(&delete, move |w, this| this.delete(w, &fingerprint));
            rows.push(more.upcast());
        }
        // These outlive the key above: deleting it promotes none of them.
        for other in state["previous"].as_array().into_iter().flatten() {
            let fingerprint = str_of(other, "fingerprint");
            let used: Vec<&str> = state["used_for"][&fingerprint]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let title = if used.is_empty() {
                "Earlier Key, Kept to Read Old Mail".to_string()
            } else {
                format!("Key for {}", used.join(", "))
            };
            let row = said(&title, &grouped(&fingerprint));
            if let Some(why) = unusable(other).filter(|_| !used.is_empty()) {
                row.set_subtitle(&format!("{}\n{why}", grouped(&fingerprint)));
            }
            let delete = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Delete Key…")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let this = Rc::downgrade(self);
            delete.connect_clicked(move |_| {
                if let Some(this) = this.upgrade()
                    && let Some(w) = this.w.upgrade()
                {
                    this.delete(w, &fingerprint);
                }
            });
            row.add_suffix(&delete);
            rows.push(row.upcast());
        }
        rows
    }

    /// The switch was turned. It shows what holds once that is settled.
    fn turn(self: &Rc<Self>, on: bool, has_key: bool) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            let params = json!({ "account": this.account });
            if on {
                // A key kept from before goes on being used.
                if has_key {
                    let result = w.core.call("pgp.account.enable", params).await;
                    if matches!(&result, Ok(answer) if answer["enabled"] == true) {
                        return w.keys_changed();
                    }
                }
                w.set_up_encryption(&this.account);
            } else {
                let sure = ask::confirm(
                    &w.front(),
                    "Turn Off Encryption?",
                    "Your key is no longer shared, and nothing more is encrypted. The key is \
                     kept, so encrypted mail you already have stays readable.",
                    "_Turn Off",
                    false,
                )
                .await;
                if sure {
                    let result = w.core.call("pgp.account.disable", params).await;
                    if w.say_failed("Couldn't turn it off", result) {
                        return w.keys_changed();
                    }
                }
            }
            this.load();
        });
    }

    fn delete(self: &Rc<Self>, w: Rc<Window>, fingerprint: &str) {
        let params = json!({ "account": self.account, "fingerprint": fingerprint });
        glib::spawn_future_local(async move {
            let sure = ask::confirm(
                &w.front(),
                "Delete This Key?",
                "Mail encrypted to it can no longer be read. This can't be undone unless you \
                 have an export or a backup of the key.",
                "_Delete",
                true,
            )
            .await;
            if sure {
                let result = w.core.call("pgp.account.deleteKey", params).await;
                w.say_failed("Couldn't delete the key", result);
                w.keys_changed();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRINT: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn fingerprints_match_however_they_are_written() {
        assert!(grouped(PRINT).starts_with("0123 4567 89AB CDEF"));
        assert!(matches(&grouped(PRINT), PRINT));
        assert!(matches(&PRINT.replace("ab", "AB:"), PRINT));
        assert!(!matches("0123 4567", PRINT), "only its beginning");
        assert!(!matches("", ""));
    }

    #[test]
    fn addresses_without_a_key_are_named() {
        let account = json!({
            "email": "Ann@example.org",
            "aliases": [{ "email": "sales@example.org" }, { "email": "desk@example.org" }],
        });
        let state = json!({
            "key": { "emails": ["ann@example.org"] },
            "used_for": { "F1": ["sales@example.org"] },
        });
        assert_eq!(uncovered(&account, &state), ["desk@example.org"]);
    }

    #[test]
    fn a_key_goes_by_its_owner() {
        let key = json!({ "user_ids": ["Ann <ann@example.org>"], "fingerprint": PRINT });
        assert_eq!(owner(&key), "Ann <ann@example.org>");
        assert_eq!(owner(&json!({ "fingerprint": PRINT })), grouped(PRINT));
    }
}
