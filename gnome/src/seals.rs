//! What a message's encryption and signature say: a mark in its header, with
//! who stands behind it, and a strip above its text when something needs
//! saying, as in Meron. Drawn by the app, never inside the message, so that
//! a message can't fake them.

use super::keys::{copy_button, grouped};
use super::{Window, label, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// How far a message's mark can be trusted.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    Verified,
    Known,
    Unconfirmed,
    Danger,
}

impl Tone {
    fn class(self) -> &'static str {
        match self {
            Tone::Verified => "success",
            Tone::Known => "dim-label",
            Tone::Unconfirmed => "warning",
            Tone::Danger => "error",
        }
    }
}

/// The tone of a message's mark; none for ordinary mail.
fn tone(crypto: &Value) -> Option<Tone> {
    if crypto["encrypted"] != true && crypto["signed"] != true {
        return None;
    }
    let problem = crypto["problem"].as_str().unwrap_or_default();
    let danger = matches!(
        problem,
        "no_key"
            | "integrity"
            | "too_large"
            | "unreadable"
            | "invalid_signature"
            | "signer_mismatch"
            | "key_revoked"
            | "key_expired"
            | "redirected"
    );
    Some(if danger || crypto["verified_conflict"] == true {
        Tone::Danger
    } else if problem == "weak_key_binding" {
        Tone::Unconfirmed
    } else {
        match crypto["trust"].as_str() {
            Some("verified") => Tone::Verified,
            Some("known") => Tone::Known,
            _ => Tone::Unconfirmed,
        }
    })
}

/// Who stands behind a message, in a sentence.
fn trust(crypto: &Value, sender: &str) -> String {
    let is = |key: &str| crypto[key] == true;
    if is("own") {
        return "Signed with your own key.".into();
    }
    match crypto["problem"].as_str().unwrap_or_default() {
        "invalid_signature" => {
            return "The signature doesn't match: the message may have been changed.".into();
        }
        "key_revoked" => return format!("Signed with a key {sender} has revoked."),
        "key_expired" => return format!("Signed after the key of {sender} expired."),
        "weak_key_binding" if !is("verified_conflict") => {
            return "The signing key uses an outdated way to say whose it is, so the sender \
                    can't be confirmed."
                .into();
        }
        "signer_mismatch" => return format!("Signed with a key that isn't {sender}'s."),
        "redirected" => {
            return "This message looks redirected and may not be what it seems.".into();
        }
        _ => {}
    }
    if is("verified_conflict") {
        format!("Signed with a different key than the one you verified for {sender}.")
    } else if is("weak_hash") {
        "Signed with an outdated method (SHA-1), which can be forged.".into()
    } else if is("partial") && is("on_list") {
        "Mailing lists often change messages, which breaks signatures.".into()
    } else if is("partial") {
        "Only part of this message is signed.".into()
    } else if crypto["trust"] == "verified" {
        format!("Signed by {sender}'s key, which you verified.")
    } else if crypto["trust"] == "known" {
        format!("Signed by {sender}'s key.")
    } else if !is("signed") {
        "Not signed: it can't be confirmed who sent it.".into()
    } else {
        "Signed with a key Meron doesn't have.".into()
    }
}

/// What goes in the strip above a message's text; the most important first.
#[derive(Debug, PartialEq)]
enum Strip {
    Problem(String),
    /// The sender's key changed; `true` when the user verified another.
    KeyChanged(bool),
    /// They shared a key: encryption could be turned on.
    Offer,
}

fn strip(crypto: &Value) -> Option<Strip> {
    let problem = crypto["problem"].as_str().unwrap_or_default();
    let changed = crypto["key_changed"] == true;
    let conflict = crypto["verified_conflict"] == true;
    // A weakly bound key must not hide that it changed.
    if problem == "weak_key_binding" && (changed || conflict) {
        return Some(Strip::KeyChanged(conflict));
    }
    if !problem.is_empty() {
        return Some(Strip::Problem(problem.to_string()));
    }
    if changed {
        return Some(Strip::KeyChanged(conflict));
    }
    (crypto["offer"] == true).then_some(Strip::Offer)
}

fn problem_text(problem: &str, sender: &str) -> String {
    match problem {
        "inline_in_html" => "This message has inline encryption that Meron can't open yet.".into(),
        "integrity" => {
            "This message was changed after it was sent, or is damaged. It isn't shown.".into()
        }
        "invalid_signature" => {
            "The signature doesn't match. The message may have been changed after it was signed."
                .into()
        }
        "no_key" => "This message is encrypted to a key Meron doesn't have.".into(),
        "partly_encrypted" => "Part of this message is encrypted, mixed with unencrypted parts. \
                               It wasn't opened: this is how some attacks try to steal encrypted \
                               text."
            .into(),
        "signer_mismatch" => {
            format!("Signed with a key that doesn't belong to {sender}. It may not be from them.")
        }
        "weak_key_binding" => "The sender couldn't be confirmed. Their signing key uses an \
                               outdated security algorithm."
            .into(),
        "redirected" => "This encrypted message looks redirected: it was not encrypted to you, \
                         or its sender was changed. It may be a copy of a message meant for, or \
                         from, someone else."
            .into(),
        "too_large" => "This encrypted message is too large to open safely.".into(),
        "key_revoked" => format!(
            "Signed with a key that {sender} has revoked. The signature doesn't count: the key \
             may have been stolen."
        ),
        "key_expired" => {
            format!("Signed with {sender}'s key after it expired. The signature doesn't count.")
        }
        _ => "This encrypted message can't be read.".into(),
    }
}

fn sender_of(message: &Value) -> String {
    match str_of(message, "from_name") {
        name if name.trim().is_empty() => str_of(message, "from_addr"),
        name => name,
    }
}

impl Window {
    /// The mark in a message's header.
    pub fn seal(self: &Rc<Self>, message: &Value) -> Option<gtk::MenuButton> {
        let crypto = &message["crypto"];
        let tone = tone(crypto)?;
        let sender = sender_of(message);
        let encrypted = crypto["encrypted"] == true;
        let what = if encrypted {
            "End-to-end encrypted"
        } else {
            "Signed, not encrypted"
        };
        let who = trust(crypto, &sender);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.add_css_class("seal-details");
        content.append(&label(what, &["heading"]));
        let line = label(&who, &[]);
        line.set_wrap(true);
        line.set_max_width_chars(36);
        line.set_ellipsize(gtk::pango::EllipsizeMode::None);
        content.append(&line);
        let signer = str_of(crypto, "signer");
        let key = if signer.is_empty() {
            str_of(crypto, "issuer")
        } else {
            signer.clone()
        };
        let popover = gtk::Popover::builder().child(&content).build();
        if !key.is_empty() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let print = label(&grouped(&key), &["caption", "monospace", "dim-label"]);
            print.set_wrap(true);
            print.set_max_width_chars(30);
            print.set_ellipsize(gtk::pango::EllipsizeMode::None);
            row.append(&print);
            row.append(&copy_button(&grouped(&key), "Copy Fingerprint"));
            content.append(&row);
        }
        if !signer.is_empty()
            && crypto["signer_stored"] == true
            && crypto["trust"] == "known"
            && crypto["own"] != true
        {
            let verify = gtk::Button::builder()
                .label("Verify Key…")
                .halign(gtk::Align::Start)
                .build();
            let (w, closing) = (Rc::downgrade(self), popover.downgrade());
            let (addr, account) = (str_of(message, "from_addr"), str_of(message, "account_id"));
            verify.connect_clicked(move |_| {
                if let Some(popover) = closing.upgrade() {
                    popover.popdown();
                }
                if let Some(w) = w.upgrade() {
                    w.verify_key(&addr, &sender, &signer, &account);
                }
            });
            content.append(&verify);
        }
        let says = format!("{what}. {who}");
        let button = gtk::MenuButton::builder()
            .icon_name(if encrypted {
                "channel-secure-symbolic"
            } else {
                "application-certificate-symbolic"
            })
            .tooltip_text(&says)
            .popover(&popover)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "seal", tone.class()])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&says)]);
        Some(button)
    }

    /// The strip above a message's text.
    pub fn seal_strip(self: &Rc<Self>, message: &Value) -> Option<gtk::Box> {
        let crypto = &message["crypto"];
        let strip = strip(crypto)?;
        let (sender, addr) = (sender_of(message), str_of(message, "from_addr"));
        let account = str_of(message, "account_id");
        let signer = str_of(crypto, "signer");
        let line = gtk::Box::new(gtk::Orientation::Vertical, 6);
        line.add_css_class("seal-strip");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let button = |title: &str, run: Box<dyn Fn(Rc<Window>)>| {
            let button = gtk::Button::with_label(title);
            let w = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    run(w);
                }
            });
            buttons.append(&button);
        };
        let turn_on = |title: &str| {
            let account = account.clone();
            button(title, Box::new(move |w| w.set_up_encryption(&account)));
        };
        let (text, danger) = match &strip {
            Strip::Problem(problem) => {
                if problem == "no_key" {
                    turn_on("Use an Existing Key…");
                }
                let mild = matches!(problem.as_str(), "inline_in_html" | "weak_key_binding");
                (problem_text(problem, &sender), !mild)
            }
            Strip::KeyChanged(conflict) => {
                if !signer.is_empty() && crypto["signer_stored"] == true {
                    let (addr, sender, account) = (addr.clone(), sender.clone(), account.clone());
                    button(
                        "Verify the New Key…",
                        Box::new(move |w| w.verify_key(&addr, &sender, &signer, &account)),
                    );
                }
                let text = if *conflict {
                    format!(
                        "Signed with a different key than the one you verified for {sender}. It \
                         may be forged, or {sender} may have a new key."
                    )
                } else {
                    format!("{sender}'s key changed. That happens with a new device or app.")
                };
                (text, *conflict)
            }
            Strip::Offer => {
                turn_on("Turn On…");
                for (title, about) in [("Not Now", addr.clone()), ("Don't Ask Again", "*".into())] {
                    let account = account.clone();
                    button(title, Box::new(move |w| w.dismiss_offer(&account, &about)));
                }
                (
                    format!(
                        "{sender} shared an OpenPGP key. Turn on encryption for this account to \
                         send encrypted mail?"
                    ),
                    false,
                )
            }
        };
        line.add_css_class(if danger { "danger" } else { "calm" });
        let said = label(&text, &["caption"]);
        said.set_wrap(true);
        said.set_ellipsize(gtk::pango::EllipsizeMode::None);
        line.append(&said);
        if buttons.first_child().is_some() {
            line.append(&buttons);
        }
        Some(line)
    }

    fn dismiss_offer(self: &Rc<Self>, account: &str, about: &str) {
        let (w, params) = (self.clone(), json!({ "account": account, "addr": about }));
        glib::spawn_future_local(async move {
            match w.core.call("pgp.offer.dismiss", params).await {
                Ok(_) => w.keys_changed(),
                Err(err) => w.say(&err),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_mail_has_no_mark() {
        assert_eq!(tone(&Value::Null), None);
        assert_eq!(tone(&json!({ "encrypted": false, "signed": false })), None);
    }

    #[test]
    fn a_problem_outweighs_a_trusted_key() {
        let mut crypto = json!({ "signed": true, "trust": "verified" });
        assert_eq!(tone(&crypto), Some(Tone::Verified));
        crypto["verified_conflict"] = json!(true);
        assert_eq!(tone(&crypto), Some(Tone::Danger));
        crypto["verified_conflict"] = json!(false);
        crypto["problem"] = json!("weak_key_binding");
        assert_eq!(tone(&crypto), Some(Tone::Unconfirmed));
        crypto["problem"] = json!("invalid_signature");
        assert_eq!(tone(&crypto), Some(Tone::Danger));
        assert!(trust(&crypto, "Ann").contains("doesn't match"));
    }

    #[test]
    fn an_unsigned_message_names_nobody() {
        let crypto = json!({ "encrypted": true, "signed": false, "trust": "unconfirmed" });
        assert_eq!(tone(&crypto), Some(Tone::Unconfirmed));
        assert!(trust(&crypto, "Ann").starts_with("Not signed"));
    }

    #[test]
    fn a_weak_key_doesnt_hide_that_it_changed() {
        let crypto = json!({ "problem": "weak_key_binding", "verified_conflict": true });
        assert_eq!(strip(&crypto), Some(Strip::KeyChanged(true)));
        assert_eq!(strip(&json!({ "offer": true })), Some(Strip::Offer));
        assert_eq!(strip(&json!({ "encrypted": true })), None);
    }
}
