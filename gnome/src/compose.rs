//! What a new message, a reply or a forward starts with, picked from a
//! conversation the way Meron picks it, and what the core's `send` takes.

use super::attachments::{Attached, Attachments, Drags, drop_area};
use super::chips::{Chips, Fields};
use super::compose_defaults::{Added, Defaults, default_from};
use super::drafts::{Keeper, Saved, Writing, Written};
use super::i18n::{because, plain, send_with, t, tf};
use super::lock::{Guard, Lock, Route, Secrecy};
use super::{Mailbox, Window, signature, str_of};
use adw::prelude::*;
use chrono::{Local, TimeZone};
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Marks a forwarded message in the body, as Meron's other apps write it.
pub const FORWARDED_MESSAGE_MARKER: &str = "---------- Forwarded message ---------";

/// A message being written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// The account it goes out from; empty lets the composer pick one.
    pub account: String,
    /// Which of the account's addresses it goes out from; empty for its own.
    pub from: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    /// Where answers to it go; empty for the address it goes out from.
    pub reply_to: String,
    pub subject: String,
    pub body: String,
    /// What keeps a reply in its conversation for every mail app.
    pub in_reply_to: String,
    pub references: String,
    /// A reply, though the message it answers may have no ID to name above.
    pub answers: bool,
    pub attachments: Vec<Attached>,
    pub secrecy: Secrecy,
    /// The message it answers, quoted: goes below what is written, and is
    /// part of the text from then on.
    pub quote: String,
    /// The body with its formatting, where it has any. Its text is the body's.
    pub rich: Option<Vec<crate::rich::Line>>,
    /// What a reopened draft carries that the composer has no field for, as
    /// the core takes it.
    pub extra: Value,
}

/// How a message is opened in the editor.
#[derive(Default)]
pub struct Opening {
    /// Keeps its draft already: a quick reply's, or a draft's from Drafts.
    pub keeper: Option<Rc<Keeper>>,
    /// Its text is whole: no signature is added.
    pub signed: bool,
    /// Whom it goes to, and from which address, is as it was left: nothing of
    /// its account's defaults is added.
    pub addressed: bool,
    /// It has formatting, which editing it here drops.
    pub formatted: bool,
}

impl Draft {
    /// A new message to someone.
    pub fn to(recipient: &str) -> Draft {
        Draft {
            to: recipient.to_string(),
            ..Draft::default()
        }
    }

    /// A reply to the conversation, from the account it is in.
    pub fn reply(account: &str, messages: &[Value], subject: &str) -> Draft {
        let target = reply_target(messages);
        let (to, cc) = target.map(recipients).unwrap_or_default();
        let (in_reply_to, references) = target.map(threading).unwrap_or_default();
        Draft {
            account: account.to_string(),
            to,
            cc,
            answers: true,
            subject: reply_subject(subject),
            in_reply_to,
            references,
            secrecy: Secrecy::about(target, Guard::Reply),
            ..Draft::default()
        }
    }

    /// The same to everyone else it reached too.
    pub fn reply_all(account: &str, messages: &[Value], subject: &str) -> Draft {
        let reply = Draft::reply(account, messages, subject);
        Draft {
            cc: cc_with(&reply.cc, &reply_all_extras(messages)),
            ..reply
        }
    }

    /// The conversation's latest message, passed on with its headers.
    pub fn forward(account: &str, messages: &[Value], subject: &str) -> Draft {
        let message = forwarded(messages);
        Draft {
            account: account.to_string(),
            subject: forward_subject(subject),
            body: message.map(forwarded_body).unwrap_or_default(),
            secrecy: Secrecy::about(message, Guard::Forward),
            // Which one the core marks as forwarded once this is sent.
            extra: message
                .map(|message| (text(message, "message_id"), text(message, "account_id")))
                .filter(|(id, _)| !id.trim().is_empty())
                .map(|(id, from)| {
                    let from = if from.is_empty() { account } else { &from };
                    json!({ "forwards": id, "forwards_account": from })
                })
                .unwrap_or_default(),
            ..Draft::default()
        }
    }

    /// Whether it goes to the address of `entry`.
    pub fn goes_to(&self, entry: &str) -> bool {
        let address = bare_address(entry);
        [&self.to, &self.cc, &self.bcc]
            .iter()
            .flat_map(|list| split_addresses(list))
            .any(|entry| bare_address(&entry) == address)
    }

    /// What the core's `send` takes. The core fills in the sender's address
    /// and name from the account.
    pub fn send_params(&self) -> Value {
        let mut params = json!({
            "account": self.account,
            "from": self.from,
            "to": self.to,
            "cc": self.cc,
            "bcc": self.bcc,
            "reply_to": self.reply_to,
            "subject": self.subject,
            "body": self.body,
            "in_reply_to": self.in_reply_to,
            "references": self.references,
            "attachments": self.attachments.iter().map(Attached::param).collect::<Vec<_>>(),
        });
        if let Some(lines) = &self.rich {
            params["html"] = json!(crate::rich::to_html(lines));
        }
        for (key, value) in self.extra.as_object().into_iter().flatten() {
            params[key] = value.clone();
        }
        self.secrecy.add_to(&mut params);
        params
    }
}

/// Whether a send that failed with `err` may have gone through all the same:
/// the connection was lost after the server had the message. The core says so
/// at the start (`UnconfirmedDelivery`).
pub fn is_unconfirmed(err: &str) -> bool {
    err.contains("SMTP delivery could not be confirmed")
}

/// What to tell of a send that failed.
pub fn send_failed(err: &str) -> String {
    if is_unconfirmed(err) {
        format!(
            "{}. {}",
            t("scheduled.uncertain"),
            t("scheduled.confirmDuplicate")
        )
    } else {
        because(t("compose.toast.sendFailed"), &err)
    }
}

/// The message forwarding the conversation passes on, if it may be.
pub fn forwarded(messages: &[Value]) -> Option<&Value> {
    latest_sent(messages).filter(|message| may_quote(message))
}

/// A forward of `message` with its formatting, where it has any. Whether some
/// is left out: what the editor has nothing for.
pub fn with_forwarded_formatting(message: &Value, mut draft: Draft) -> (Draft, bool) {
    let html = text(message, "body_html");
    if !super::drafts::has_formatting(&html) {
        return (draft, false);
    }
    let Some(lines) = super::rich::from_html(&html) else {
        return (draft, true);
    };
    let head = forwarded_head(message);
    let head = head.strip_suffix('\n').unwrap_or(&head);
    let mut whole: Vec<super::rich::Line> = head
        .split('\n')
        .map(|line| match line {
            "" => Vec::new(),
            line => vec![super::rich::Run {
                text: line.to_string(),
                marks: Default::default(),
            }],
        })
        .collect();
    whole.extend(lines);
    draft.body = super::rich::plain(&whole);
    draft.rich = Some(whole);
    (draft, false)
}

/// How far the signature put above a forwarded message moved it down.
fn moved_down(body: &str, whole: &str) -> i32 {
    let at = |text: &str| {
        let at = text.find(FORWARDED_MESSAGE_MARKER)?;
        Some(text[..at].chars().count() as i32)
    };
    match (at(body), at(whole)) {
        (Some(before), Some(now)) => now - before,
        _ => 0,
    }
}

/// The conversation's latest message, whoever sent it. Drafts never count,
/// as they were never sent, nor do replies that aren't yet.
fn latest_sent(messages: &[Value]) -> Option<&Value> {
    messages.iter().rev().find(|message| {
        message["folder_role"].as_str() != Some("drafts") && message["unsent"] != true
    })
}

/// The message a reply answers: the latest one from someone else, preferring
/// one that takes replies, so a no-reply notice or a bounce doesn't take it.
/// Drafts never count, as they were never sent.
pub fn reply_target(messages: &[Value]) -> Option<&Value> {
    let sent: Vec<&Value> = messages
        .iter()
        .filter(|message| message["folder_role"].as_str() != Some("drafts"))
        .collect();
    let received: Vec<&Value> = sent
        .iter()
        .copied()
        .filter(|message| !message["outgoing"].as_bool().unwrap_or(false))
        .collect();
    received
        .iter()
        .rev()
        .find(|message| message["reply"]["accepts_replies"].as_bool() != Some(false))
        .or(received.last())
        .or(sent.last())
        .copied()
}

/// The alias of `account` a reply to the conversation goes out from: the one
/// it was last written from, else the one it was sent to, else the account's
/// default. Empty for the account's own address.
pub fn answering_alias(account: &Value, messages: &[Value]) -> String {
    let own = str_of(account, "email").to_lowercase();
    let aliases: Vec<String> = account["aliases"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|alias| str_of(alias, "email"))
        .collect();
    let alias = |address: &str| {
        aliases
            .iter()
            .find(|alias| alias.eq_ignore_ascii_case(address))
            .cloned()
    };
    let last_from = messages
        .iter()
        .rev()
        .filter(|message| {
            message["outgoing"].as_bool() == Some(true)
                && message["folder_role"].as_str() != Some("drafts")
                && message["unsent"] != true
        })
        .map(|message| bare_address(&text(message, "from_addr")))
        .find(|from| *from == own || alias(from).is_some());
    if let Some(from) = last_from {
        return alias(&from).filter(|_| from != own).unwrap_or_default();
    }
    let Some(target) = reply_target(messages) else {
        return default_from(account);
    };
    let reached: Vec<String> =
        split_addresses(&format!("{}, {}", text(target, "to"), text(target, "cc")))
            .iter()
            .map(|entry| bare_address(entry))
            .collect();
    if reached.contains(&own) {
        return String::new();
    }
    if let Some(alias) = reached.iter().find_map(|address| alias(address)) {
        return alias;
    }
    // Else the only one at a domain it was sent to.
    let domain = |address: &str| {
        let (_, domain) = address.rsplit_once('@')?;
        Some(domain.trim().to_lowercase()).filter(|domain| !domain.is_empty())
    };
    let domains: Vec<String> = reached.iter().filter_map(|to| domain(to)).collect();
    let mut near: Vec<String> = Vec::new();
    for address in std::iter::once(&own).chain(&aliases) {
        if domain(address).is_some_and(|domain| domains.contains(&domain))
            && !near.iter().any(|known| known.eq_ignore_ascii_case(address))
        {
            near.push(address.clone());
        }
    }
    match &near[..] {
        [only] if *only == own => String::new(),
        [only] => only.clone(),
        _ => default_from(account),
    }
}

/// The address of `account` a copy of `message` goes out from: the one it was
/// sent from, when that is one of the account's, its own spelled out. Else
/// empty, for the account's default.
pub fn sent_from(account: &Value, message: &Value) -> String {
    let from = bare_address(&text(message, "from_addr"));
    let aliases = account["aliases"].as_array().into_iter().flatten();
    std::iter::once(str_of(account, "email"))
        .chain(aliases.map(|alias| str_of(alias, "email")))
        .find(|address| !address.is_empty() && address.eq_ignore_ascii_case(&from))
        .unwrap_or_default()
}

/// Whom a reply goes to, as the core worked it out (the Reply-To header,
/// and no one of our own).
fn recipients(message: &Value) -> (String, String) {
    let reply = &message["reply"];
    if reply.is_object() {
        return (text(reply, "to"), text(reply, "cc"));
    }
    (sender(message), String::new())
}

/// The people Reply all would add to a reply to the conversation, as in
/// Meron: everyone in its reply-all form whom the plain reply doesn't reach,
/// as address-list entries with their names.
pub fn reply_all_extras(messages: &[Value]) -> Vec<String> {
    let Some(reply) = reply_target(messages).map(|target| &target["reply"]) else {
        return Vec::new();
    };
    if reply["all_adds_recipients"].as_bool() != Some(true) {
        return Vec::new();
    }
    let reached: Vec<String> =
        split_addresses(&format!("{}, {}", text(reply, "to"), text(reply, "cc")))
            .iter()
            .map(|entry| bare_address(entry))
            .collect();
    split_addresses(&format!(
        "{}, {}",
        text(reply, "all_to"),
        text(reply, "all_cc")
    ))
    .into_iter()
    .filter(|entry| !reached.contains(&bare_address(entry)))
    .collect()
}

/// `cc` with the `added` entries copied in as well.
pub fn cc_with(cc: &str, added: &[String]) -> String {
    std::iter::once(cc.trim())
        .chain(added.iter().map(|entry| entry.trim()))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The button that shows and hides Cc and Bcc, with `count` in them. They get
/// the message either way, so hidden, it says how many there are.
fn copies_label(shown: bool, count: usize) -> String {
    match (shown, count) {
        (true, _) => t("composer.actions.hideCcBcc").to_string(),
        (false, 0) => t("composer.actions.ccBcc").to_string(),
        (false, _) => format!("{} ({count})", t("composer.actions.ccBcc")),
    }
}

/// Whether `text` is an address and nothing else.
pub fn is_bare_address(text: &str) -> bool {
    let odd = |char: char| char.is_whitespace() || "<>,;\"\\".contains(char);
    text.split_once('@').is_some_and(|(user, domain)| {
        !user.is_empty() && !domain.is_empty() && !domain.contains('@') && !text.contains(odd)
    })
}

/// An address list's entries, as the core splits what it sends to: at the
/// commas and semicolons between them, not those inside a quoted name or an
/// address, and at a space between two addresses alone. In a quoted name, `\"` and `\\` are
/// a quote and a backslash, as the core writes them.
pub fn split_addresses(list: &str) -> Vec<String> {
    let (mut entries, mut entry) = (Vec::new(), String::new());
    let (mut quoted, mut angled) = (false, false);
    let mut chars = list.char_indices();
    while let Some((at, char)) = chars.next() {
        match char {
            // Pasted from a spreadsheet, or one to a line.
            '\t' | '\r' | '\n' => {
                entries.push(std::mem::take(&mut entry));
                (quoted, angled) = (false, false);
                continue;
            }
            '\\' if quoted => {
                entry.push(char);
                if let Some((_, escaped)) = chars.next() {
                    entry.push(escaped);
                }
                continue;
            }
            '"' => quoted = !quoted,
            '<' if !quoted => angled = true,
            '>' if !quoted => angled = false,
            ',' | ';' if !quoted && !angled => {
                entries.push(std::mem::take(&mut entry));
                continue;
            }
            ' ' if !quoted && !angled && is_bare_address(entry.trim()) => {
                let next = list[at..]
                    .trim_start()
                    .split(|char: char| char.is_whitespace() || char == ',' || char == ';')
                    .next();
                if next.is_some_and(is_bare_address) {
                    entries.push(std::mem::take(&mut entry));
                    continue;
                }
            }
            _ => {}
        }
        entry.push(char);
    }
    entries.push(entry);
    entries
        .into_iter()
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect()
}

/// One entry for `address` under `name`: the name quoted when it holds
/// what would split or misread the entry, the address alone when there is
/// no name to give.
pub fn named_address(name: &str, address: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case(address) {
        return address.to_string();
    }
    if name.contains([',', '"', '<', '>', ';', '@', '\\', '(', ')', ':']) {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\" <{address}>")
    } else {
        format!("{name} <{address}>")
    }
}

/// The address alone, lowercased: what tells two entries for the same
/// person apart from two people.
pub fn bare_address(entry: &str) -> String {
    address_as_written(entry).to_lowercase()
}

/// The same with its capitals, which some mail servers tell apart.
pub fn address_as_written(entry: &str) -> &str {
    let inner = match (entry.rfind('<'), entry.rfind('>')) {
        (Some(open), Some(close)) if open < close => &entry[open + 1..close],
        _ => entry,
    };
    inner.trim()
}

/// The name an entry gives, else its address.
pub fn address_name(entry: &str) -> String {
    let name = entry.rfind('<').map_or("", |open| &entry[..open]).trim();
    let name = name
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
        .map_or_else(|| name.to_string(), unescape_quoted)
        .trim()
        .to_string();
    if name.is_empty() {
        bare_address(entry)
    } else {
        name
    }
}

/// A quoted name's text: `\"` a quote, `\\` a backslash.
fn unescape_quoted(quoted: &str) -> String {
    let mut text = String::new();
    let mut chars = quoted.chars();
    while let Some(char) = chars.next() {
        text.push(if char == '\\' {
            chars.next().unwrap_or(char)
        } else {
            char
        });
    }
    text
}

/// An address list by its names, the first two spelled out, the rest
/// counted: "Ann, Bob +2", as in Meron.
pub fn summarize_addresses(list: &str) -> String {
    let names: Vec<String> = split_addresses(list)
        .iter()
        .map(|entry| address_name(entry))
        .collect();
    if names.len() <= 2 {
        return names.join(", ");
    }
    format!("{} +{}", names[..2].join(", "), names.len() - 2)
}

/// The parent's Message-ID, and its ancestry with the parent added.
fn threading(message: &Value) -> (String, String) {
    let parent = text(message, "message_id").trim().to_string();
    if parent.is_empty() {
        return (String::new(), String::new());
    }
    let mut references: Vec<&str> = message["references"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if !references.contains(&parent.as_str()) {
        references.push(&parent);
    }
    let references = references.join(" ");
    (parent, references)
}

pub fn reply_subject(subject: &str) -> String {
    if subject.to_lowercase().starts_with("re:") {
        subject.to_string()
    } else {
        format!("Re: {subject}")
    }
}

fn forward_subject(subject: &str) -> String {
    let subject = subject.trim();
    let lower = subject.to_lowercase();
    if subject.is_empty() {
        "Fwd: (no subject)".to_string()
    } else if lower.starts_with("fwd:") || lower.starts_with("fw:") {
        subject.to_string()
    } else {
        format!("Fwd: {subject}")
    }
}

/// Decrypted mail is passed on only when its sender is shown to have written
/// it, as in Meron's other apps.
fn may_quote(message: &Value) -> bool {
    let crypto = &message["crypto"];
    !crypto["encrypted"].as_bool().unwrap_or(false)
        || crypto["trust"].as_str() != Some("unconfirmed")
}

fn sent_at(message: &Value) -> String {
    Local
        .timestamp_opt(message["date"].as_i64().unwrap_or(0), 0)
        .single()
        .map(|when| when.format("%A, %-d %B %Y at %H:%M").to_string())
        .unwrap_or_default()
}

/// The message a reply to the conversation answers, quoted as Meron does.
/// Empty for encrypted mail, whose text never leaves here by itself, and for
/// one without a text.
pub fn reply_quote(messages: &[Value]) -> String {
    let Some(message) =
        reply_target(messages).filter(|message| message["crypto"]["encrypted"] != true)
    else {
        return String::new();
    };
    let body = body_of(message);
    if body.trim().is_empty() {
        return String::new();
    }
    let quoted: Vec<String> = body
        .trim_end()
        .lines()
        .map(|line| match line {
            "" => ">".to_string(),
            line => format!("> {line}"),
        })
        .collect();
    format!(
        "On {}, {} wrote:\n{}",
        sent_at(message),
        sender(message),
        quoted.join("\n")
    )
}

/// The message without the earlier mail it quotes under its own text, which
/// says nothing of what is answered. One of nothing else stays whole.
pub fn without_quoted_tail(message: &Value) -> Value {
    let body = text(message, "body");
    let own = message["body_quote_start"]
        .as_u64()
        .and_then(|at| super::reader::split_at_utf16(&body, at as usize))
        .map(|(own, _)| own.trim_end())
        .filter(|own| !own.is_empty());
    let mut message = message.clone();
    if let Some(own) = own {
        message["body"] = json!(own);
        message["body_quote_start"] = Value::Null;
    }
    message
}

/// A passage picked in a message, quoted for the reply written under it. The
/// blank lines around it go; empty when there is nothing else.
pub fn passage_quote(passage: &str) -> String {
    let passage = passage
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{a0}', " ");
    let lines: Vec<&str> = passage.lines().map(str::trim_end).collect();
    let Some(first) = lines.iter().position(|line| !line.is_empty()) else {
        return String::new();
    };
    let last = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .unwrap_or(first);
    let quoted: Vec<String> = lines[first..=last]
        .iter()
        .map(|line| match *line {
            "" => ">".to_string(),
            line => format!("> {line}"),
        })
        .collect();
    quoted.join("\n")
}

/// What is written, with `quote` below it.
pub fn with_quote(written: &str, quote: &str) -> String {
    if quote.is_empty() {
        written.to_string()
    } else {
        format!("{}\n\n{quote}", written.trim_end())
    }
}

fn forwarded_body(message: &Value) -> String {
    format!("{}{}", forwarded_head(message), body_of(message))
}

/// A message's text: its HTML's, where it came with none of its own.
fn body_of(message: &Value) -> String {
    let body = text(message, "body");
    if body.trim().is_empty() {
        super::rich::text_of_mail(&text(message, "body_html"))
    } else {
        body
    }
}

/// What says of a forwarded message whose it was, over its text.
fn forwarded_head(message: &Value) -> String {
    let date = sent_at(message);
    let subject = match text(message, "subject") {
        subject if subject.trim().is_empty() => t("threads.noSubject").to_string(),
        subject => subject,
    };
    let header: Vec<String> = [
        (t("composer.fields.from"), sender(message)),
        (t("scheduled.date"), date),
        (t("composer.fields.subject"), subject),
        (t("composer.fields.to"), text(message, "to")),
        (t("composer.fields.cc"), text(message, "cc")),
    ]
    .into_iter()
    .filter(|(_, value)| !value.trim().is_empty())
    .map(|(name, value)| format!("{name}: {value}"))
    .collect();
    format!("\n\n{FORWARDED_MESSAGE_MARKER}\n{}\n\n", header.join("\n"))
}

fn sender(message: &Value) -> String {
    let (name, address) = (text(message, "from_name"), text(message, "from_addr"));
    if name.is_empty() {
        address
    } else {
        format!("{name} <{address}>")
    }
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

fn reroute(lock: &std::rc::Weak<Lock>) {
    if let Some(lock) = lock.upgrade() {
        lock.rerouted();
    }
}

/// Accounts mail can go out from: not feeds, not the local folders, and not
/// one waiting to be signed in again.
pub fn sendable(account: &Value) -> bool {
    account["provider"].as_str() != Some("rss")
        && account["auth_type"].as_str() != Some("rss")
        && account["id"].as_str() != Some("local")
        && account["needs_reconnect"].as_bool() != Some(true)
}

impl Window {
    /// Whether to send a message `keeper` keeps, asked when it may have been
    /// delivered already.
    pub async fn sure_to_send_again(&self, keeper: &Keeper) -> bool {
        !keeper.may_have_gone()
            || crate::ask::confirm(
                &self.front(),
                t("scheduled.uncertain"),
                t("scheduled.confirmDuplicate"),
                t("buttons.send"),
                true,
            )
            .await
    }

    /// The account it was written in is gone: whether to send it from the one
    /// that took its place, which the user didn't choose.
    async fn sure_of_sender(&self, keeper: &Keeper, draft: &Draft) -> bool {
        if !keeper.is_held() {
            return true;
        }
        let from = match self.account(&draft.account) {
            Some(account) if draft.from.is_empty() => str_of(&account, "email"),
            _ => draft.from.clone(),
        };
        let from = format!("{}: {from}", t("composer.fields.from"));
        let (gone, send) = (t("scheduled.orphaned"), t("buttons.send"));
        let sure = crate::ask::confirm(&self.front(), gone, &from, send, false).await;
        if sure {
            keeper.release();
        }
        sure
    }

    // feature: compose.send
    /// A new message, in a tab of its own as in Meron, so reading and switching
    /// threads go on while it is open. Whether it opened: with no account to
    /// send from, it doesn't.
    pub fn compose(self: &Rc<Self>, draft: Draft) -> bool {
        self.come_forward();
        self.compose_from(draft, Opening::default())
    }

    /// The same for a message being written already.
    pub fn compose_from(self: &Rc<Self>, mut draft: Draft, opening: Opening) -> bool {
        // Local Folders send nothing: an answer to mail there goes out from
        // any account, as in Meron.
        if draft.account == "local" {
            draft.account.clear();
        }
        let accounts: Vec<Value> = self
            .accounts
            .borrow()
            .iter()
            .filter(|account| sendable(account))
            .cloned()
            .collect();
        if accounts.is_empty() {
            self.toasts.add_toast(adw::Toast::new(t(
                "compose.toast.addMailAccountBeforeComposing",
            )));
            self.clone().add_account();
            return false;
        }
        // A reply belongs to its thread's account; from another address it
        // would land in that thread as a stranger. A draft lives in its
        // account's Drafts.
        let kept = opening
            .keeper
            .as_ref()
            .is_some_and(|keeper| keeper.has_copy());
        let bound = !draft.account.is_empty() && (!draft.in_reply_to.is_empty() || kept);
        if bound && !accounts.iter().any(|a| str_of(a, "id") == draft.account) {
            self.toasts.add_toast(adw::Toast::new(&tf(
                "mobile.status.cantSignIn",
                &[("account", &draft.account)],
            )));
            return false;
        }
        let senders = senders(&accounts);
        let names: Vec<&str> = senders.iter().map(|sender| sender.label.as_str()).collect();
        // From the reply's address, else the mailbox shown, else the first.
        let shown = match &*self.mailbox.borrow() {
            Mailbox::Account { id, .. } => id.clone(),
            _ => String::new(),
        };
        let chosen = first_sender(&accounts, &senders, &draft, &shown, opening.addressed);
        let defaults_of = {
            let accounts = accounts.clone();
            move |id: &str| {
                let account = accounts.iter().find(|account| str_of(account, "id") == id);
                account.map(Defaults::of).unwrap_or_default()
            }
        };
        let defaults = defaults_of(&senders[chosen].account);
        let added = (!opening.addressed).then(|| defaults.add_to(&mut draft));
        let added = Rc::new(RefCell::new(added));
        let from = gtk::DropDown::from_strings(&names);
        from.set_selected(chosen as u32);
        from.set_halign(gtk::Align::Start);
        from.add_css_class("compose-from");
        // A long address is cut short in the row, not in the list it opens:
        // whole, it would widen the message past a narrow window.
        from.set_list_factory(from.factory().as_ref());
        let shortened = gtk::SignalListItemFactory::new();
        shortened.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(name) = item.item().and_downcast::<gtk::StringObject>() {
                item.set_child(Some(&super::label(&name.string(), &[])));
            }
        });
        from.set_factory(Some(&shortened));

        let together = Rc::<Fields>::default();
        let [to, cc, bcc, reply_to] = [&draft.to, &draft.cc, &draft.bcc, &draft.reply_to]
            .map(|list| Chips::new(list, &together));
        let subject = gtk::Entry::builder().has_frame(false).hexpand(true).build();
        let copies = gtk::ToggleButton::builder()
            .valign(gtk::Align::Start)
            .active(!draft.cc.is_empty() || !draft.bcc.is_empty())
            .css_classes(["flat", "compose-copies"])
            .build();
        // How many are in them, which hiding them doesn't take out.
        let copied: Rc<dyn Fn() -> usize> = {
            let fields = [Rc::downgrade(&cc), Rc::downgrade(&bcc)];
            Rc::new(move || {
                let fields = fields.iter().filter_map(std::rc::Weak::upgrade);
                fields
                    .map(|field| split_addresses(&field.text()).len())
                    .sum()
            })
        };
        let name_copies: Rc<dyn Fn()> = {
            let (button, copied) = (copies.downgrade(), copied.clone());
            Rc::new(move || {
                if let Some(button) = button.upgrade() {
                    button.set_label(&copies_label(button.is_active(), copied()));
                }
            })
        };
        name_copies();
        for field in [&cc, &bcc] {
            let name_copies = name_copies.clone();
            field.connect_changed(move || name_copies());
        }
        copies.connect_active_notify(move |_| name_copies());
        // Who and what about, as Meron lays it out: the names in a column, and
        // what they name beside them.
        let fields = gtk::Box::new(gtk::Orientation::Vertical, 0);
        fields.add_css_class("compose-fields");
        let names_column = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        // `typed` is the part of `field` that takes the keyboard.
        let row = |name: &str, field: &gtk::Widget, typed: &gtk::Widget| {
            let name_label = super::label(name, &["dim-label"]);
            name_label.set_ellipsize(gtk::pango::EllipsizeMode::None);
            names_column.add_widget(&name_label);
            name_label.set_valign(gtk::Align::Start);
            typed.update_property(&[gtk::accessible::Property::Label(name)]);
            // A press on the name goes to what it names.
            let press = gtk::GestureClick::new();
            let named = typed.downgrade();
            press.connect_released(move |_, _, _, _| {
                if let Some(field) = named.upgrade() {
                    field.grab_focus();
                }
            });
            name_label.add_controller(press);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.add_css_class("compose-field");
            row.append(&name_label);
            row.append(field);
            fields.append(&row);
            row
        };
        // Nothing to choose with one address to send from.
        row(
            t("composer.fields.from"),
            from.upcast_ref(),
            from.upcast_ref(),
        )
        .set_visible(senders.len() > 1 || opening.keeper.as_ref().is_some_and(|k| k.is_held()));
        row(
            t("composer.fields.to"),
            to.widget().upcast_ref(),
            to.entry.upcast_ref(),
        )
        .append(&copies);
        for copy_row in [
            row(
                t("composer.fields.cc"),
                cc.widget().upcast_ref(),
                cc.entry.upcast_ref(),
            ),
            row(
                t("composer.fields.bcc"),
                bcc.widget().upcast_ref(),
                bcc.entry.upcast_ref(),
            ),
        ] {
            copies
                .bind_property("active", &copy_row, "visible")
                .sync_create()
                .build();
        }
        // For a message that has one, or whose account sets one. Once shown it
        // stays, so clearing it doesn't take the field away.
        let reply_to_row = row(
            t("chat.replyTo"),
            reply_to.widget().upcast_ref(),
            reply_to.entry.upcast_ref(),
        );
        reply_to_row
            .set_visible(!draft.reply_to.trim().is_empty() || !defaults.reply_to.trim().is_empty());
        let first = Rc::downgrade(&cc);
        copies.connect_clicked(move |copies| {
            if let Some(cc) = first.upgrade().filter(|_| copies.is_active()) {
                cc.entry.grab_focus();
            }
        });
        // Cc and Bcc open for a chip being dragged, to fold away again if it
        // went elsewhere. After the drag has begun or ended, not amid it.
        let opened = Rc::new(Cell::new(None));
        let copying = copies.downgrade();
        // Somebody undone back into Cc and Bcc hidden as empty is shown.
        let was_empty = Rc::new(Cell::new(copied() == 0));
        for field in [&cc, &bcc] {
            let (copies, was_empty) = (copies.downgrade(), was_empty.clone());
            let copied = copied.clone();
            field.connect_changed(move || {
                let empty = copied() == 0;
                if was_empty.replace(empty)
                    && !empty
                    && let Some(copies) = copies.upgrade()
                {
                    copies.set_active(true);
                }
            });
        }
        together.connect(move |begins| {
            let (opened, copying, copied) = (opened.clone(), copying.clone(), copied.clone());
            glib::idle_add_local_once(move || {
                let Some(copies) = copying.upgrade() else {
                    return;
                };
                if begins {
                    if !copies.is_active() {
                        opened.set(Some(copied()));
                        copies.set_active(true);
                    }
                } else if opened.take() == Some(copied()) {
                    copies.set_active(false);
                }
            });
        });
        row(
            t("composer.fields.subject"),
            subject.upcast_ref(),
            subject.upcast_ref(),
        );
        let body = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(14)
            .bottom_margin(14)
            .left_margin(16)
            .right_margin(16)
            .build();
        body.add_css_class("compose-body");
        let body_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&body)
            .build();
        let rich = crate::rich::Rich::new(&body);
        // feature: compose.attachments
        let attachments = Attachments::new(draft.attachments.clone());
        let form = gtk::Box::new(gtk::Orientation::Vertical, 0);
        form.add_css_class("compose-form");
        form.append(&fields);
        form.append(&rich.bar);
        form.append(&body_scroll);
        form.append(attachments.widget());

        let attach = gtk::Button::from_icon_name("mail-attachment-symbolic");
        attach.set_tooltip_text(Some(t("composer.actions.attachFiles")));
        attach.add_css_class("flat");
        let (picking, w) = (attachments.clone(), self.clone());
        attach.connect_clicked(move |_| picking.pick(&w.window, &w.toasts));
        attachments.accept_images(&body, self.core.profile.draft_files(""), &self.toasts);
        let discard = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(t("buttons.discard"))
            .css_classes(["flat"])
            .build();
        let send_label = adw::ButtonContent::builder()
            .icon_name("mail-send-symbolic")
            .label(t("buttons.send"))
            .build();
        let send = gtk::Button::builder()
            .child(&send_label)
            .tooltip_text(send_with("Ctrl+Enter"))
            .build();
        send.add_css_class("suggested-action");
        // Send, and the arrow beside it to send later, which joins once there
        // is a send to put off.
        let sending = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        sending.add_css_class("linked");
        sending.add_css_class("compose-send");
        sending.append(&send);
        let actions = gtk::ActionBar::new();
        actions.add_css_class("compose-actions");
        actions.pack_start(&attach);
        actions.pack_end(&sending);
        // Whether it goes out encrypted, by the keys of whom it goes to.
        let lock = {
            let (from, senders) = (from.clone(), senders.clone());
            let fields = [to.clone(), cc.clone(), bcc.clone()];
            let in_reply_to = draft.in_reply_to.clone();
            Lock::new(self, draft.secrecy.clone(), move || {
                let sender = &senders[from.selected() as usize];

                Route {
                    account: sender.account.clone(),
                    from: sender.from.clone(),
                    to: fields.iter().map(|field| field.text()).collect(),
                    in_reply_to: in_reply_to.clone(),
                }
            })
        };
        let [sign, padlock] = lock.buttons();
        let note = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();

        // The signature is part of the text, to edit or take out. None for a
        // text that came signed: what it is signed with isn't known.
        let signed = Rc::new(RefCell::new(
            (!opening.signed).then(|| self.signature_of(&senders[chosen].account)),
        ));
        let whole = &with_quote(
            &signature::sign(&draft.body, signed.borrow().as_deref().unwrap_or_default()),
            &draft.quote,
        );
        body.buffer().set_text(whole);
        // Formatted as the account's mail is read, as in Meron. It goes out
        // so only once there is formatting in it. The format set for all mail
        // comes first, but for formatting that is there already.
        rich.set_on(
            draft.rich.is_some()
                || match self.prefs.format() {
                    "rich" => true,
                    "plain" => false,
                    _ => senders[chosen].formats,
                },
        );
        rich.show(
            draft.rich.as_deref().unwrap_or_default(),
            moved_down(&draft.body, whole),
        );
        if signed.borrow().is_some() {
            rich.show_signature(&self.signature_html_of(&senders[chosen].account));
        }
        let switch = self.rich_switch(&rich);
        actions.pack_start(&switch);
        actions.pack_start(sign);
        actions.pack_start(padlock);
        // Away from Send, not to be pressed for it.
        actions.pack_start(&discard);
        actions.pack_start(&note);
        // The cursor goes above a forwarded message, not below it.
        body.buffer().place_cursor(&body.buffer().start_iter());

        let sheet = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sheet.append(&self.tab_head(t("composer.actions.newMessage")));
        let formatted = adw::Banner::builder()
            .title(t("gnome.compose.textOnly"))
            .revealed(opening.formatted)
            .build();
        sheet.append(&formatted);
        sheet.append(&form);
        lock.notes().add_css_class("lock-notes");
        sheet.append(lock.notes());
        sheet.append(&actions);
        let area = gtk::Overlay::builder().child(&sheet).build();
        let files = attachments.downgrade();
        drop_area(&area, Drags::Any, &self.toasts, move || files.upgrade());
        let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
        view.append(&area);
        let page = self.open_tab(
            &view,
            t("composer.actions.newMessage"),
            "document-edit-symbolic",
        );

        for field in [&to, &cc, &bcc, &reply_to] {
            let (from, senders) = (from.downgrade(), senders.clone());
            let taking = Rc::downgrade(field);
            let accept: crate::recipients::Accept = Box::new(move |text| {
                if let Some(field) = taking.upgrade() {
                    field.accept(text);
                }
            });
            let account = move || {
                from.upgrade()
                    .and_then(|from| senders.get(from.selected() as usize))
                    .map(|sender| sender.account.clone())
                    .unwrap_or_default()
            };
            self.suggest_recipients(&field.entry, account, Some(accept));
        }

        // The tab is named after the subject as it is typed, as in Meron.
        // The handlers here hold the tab and its fields weakly: they are kept
        // by them, and a closed tab would never go.
        let named = page.downgrade();
        subject.connect_changed(move |entry| {
            let Some(named) = named.upgrade() else { return };
            let text = entry.text();
            let title = if text.is_empty() {
                t("composer.actions.newMessage").to_string()
            } else {
                text.to_string()
            };
            named.set_title(&title);
            named.set_tooltip(&glib::markup_escape_text(&title));
        });
        // The message as its fields have it now.
        let written = {
            let (from, to, cc, bcc, reply_to, subject, buffer) = (
                from.clone(),
                to.clone(),
                cc.clone(),
                bcc.clone(),
                reply_to.clone(),
                subject.clone(),
                body.buffer(),
            );
            let (files, signed) = (attachments.clone(), signed.clone());
            let lock = lock.clone();
            let rich = rich.clone();
            let (senders, added) = (senders.clone(), added.clone());
            let (answers, quote) = (draft.answers, draft.quote.clone());
            let (in_reply_to, references, extra) = (
                draft.in_reply_to.clone(),
                draft.references.clone(),
                draft.extra.clone(),
            );
            move || {
                let sender = &senders[from.selected() as usize];
                let mut draft = Draft {
                    account: sender.account.clone(),
                    from: sender.from.clone(),
                    to: to.text(),
                    cc: cc.text(),
                    bcc: bcc.text(),
                    reply_to: reply_to.text(),
                    subject: subject.text().to_string(),
                    body: buffer
                        .text(&buffer.start_iter(), &buffer.end_iter(), false)
                        .to_string(),
                    in_reply_to: in_reply_to.clone(),
                    references: references.clone(),
                    answers,
                    attachments: files.files(),
                    secrecy: lock.secrecy(),
                    quote: String::new(),
                    rich: Some(rich.lines())
                        .filter(|lines| rich.is_on() && crate::rich::is_formatted(lines)),
                    extra: extra.clone(),
                };
                // The quote alone is nothing written either.
                let text = draft.body.trim();
                let text = text.strip_suffix(quote.trim()).unwrap_or(text).trim();
                // Nor is what the account's defaults put there.
                let addressed = !draft.subject.trim().is_empty()
                    || !added
                        .borrow()
                        .as_ref()
                        .unwrap_or(&Added::default())
                        .is_all_of(&draft);
                // A reply is addressed from the start.
                let blank = (text.is_empty()
                    || text == signed.borrow().as_deref().unwrap_or_default().trim())
                    && draft.attachments.is_empty()
                    && (!addressed || draft.answers || !draft.in_reply_to.is_empty());
                if blank {
                    // A lock put on by itself is nothing written.
                    draft.secrecy = Secrecy::default();
                }
                Written { draft, blank }
            }
        };
        let keeper = opening.keeper.unwrap_or_else(|| Keeper::new(&self.core));

        let (w, closing, form_shown) = (self.clone(), page.downgrade(), view.downgrade());
        let discarding = keeper.clone();
        discard.connect_clicked(move |_| {
            let (Some(page), Some(form)) = (closing.upgrade(), form_shown.upgrade()) else {
                return;
            };
            let (w, keeper) = (w.clone(), discarding.clone());
            glib::spawn_future_local(async move {
                if keeper.is_worth_asking() && !w.sure_to_discard().await {
                    return;
                }
                form.set_sensitive(false);
                let turn = keeper.turn().await;
                let bubbles = w.bubbles_of(&keeper);
                let ended = keeper.end(&turn).await;
                drop(turn);
                match ended {
                    Ok(()) => bubbles.iter().for_each(|bubble| bubble.set_visible(false)),
                    Err(err) => {
                        w.say(&because(t("mobile.status.draftDiscardFailed"), &err));
                    }
                }
                w.tabs.close_page(&page);
                w.clone().mail_changed();
            });
        });

        let busy = Rc::new(Cell::new(false));
        let send_now = {
            let w = self.clone();
            let keeper = keeper.clone();
            let attachments = attachments.downgrade();
            let lock = lock.clone();
            let (to, send, send_label, discard) = (
                Rc::downgrade(&to),
                send.downgrade(),
                send_label.downgrade(),
                discard.downgrade(),
            );
            let (fields, body, page) = (fields.downgrade(), body.downgrade(), page.downgrade());
            // Sends now, or leaves it to go out at a moment.
            move |at: Option<i64>| {
                let (Some(to), Some(send), Some(send_label), Some(discard)) = (
                    to.upgrade(),
                    send.upgrade(),
                    send_label.upgrade(),
                    discard.upgrade(),
                ) else {
                    return;
                };
                let (Some(fields), Some(body), Some(page), Some(attachments)) = (
                    fields.upgrade(),
                    body.upgrade(),
                    page.upgrade(),
                    attachments.upgrade(),
                ) else {
                    return;
                };
                if busy.get() || attachments.wait_for_pending(&w.toasts) {
                    return;
                }
                let Some(Written { draft, .. }) = keeper.written() else {
                    return;
                };
                if draft.to.trim().is_empty() {
                    w.toasts.add_toast(adw::Toast::new(t(
                        "composer.status.addRecipientBeforeSending",
                    )));
                    to.entry.grab_focus();
                    return;
                }
                busy.set(true);
                send.set_sensitive(false);
                send_label.set_label(t("composer.status.sending"));
                // The files stay as they are while it goes out.
                attachments.set_locked(true);
                w.sends.set(w.sends.get() + 1);
                // Nor does the rest change, or go.
                let held = [
                    fields.clone().upcast::<gtk::Widget>(),
                    body.clone().upcast(),
                    discard.clone().upcast(),
                ];
                held.iter().for_each(|widget| widget.set_sensitive(false));
                let (w, page, send, send_label, busy, attachments, keeper) = (
                    w.clone(),
                    page.clone(),
                    send.clone(),
                    send_label.clone(),
                    busy.clone(),
                    attachments.clone(),
                    keeper.clone(),
                );
                let lock = lock.clone();
                glib::spawn_future_local(async move {
                    let unlock = || {
                        busy.set(false);
                        w.sends.set(w.sends.get() - 1);
                        w.sends_kept.set(w.sends_kept.get() + 1);
                        attachments.set_locked(false);
                        held.iter().for_each(|widget| widget.set_sensitive(true));
                        send.set_sensitive(true);
                        send_label.set_label(t("buttons.send"));
                    };
                    if !w.sure_of_sender(&keeper, &draft).await {
                        return unlock();
                    }
                    if !w
                        .sure_of_recipients(&[&draft.to, &draft.cc, &draft.bcc, &draft.reply_to])
                        .await
                    {
                        return unlock();
                    }
                    if draft.subject.trim().is_empty()
                        && !w.sure_without_subject(at.is_some()).await
                    {
                        return unlock();
                    }
                    if !w.sure_to_send_again(&keeper).await {
                        return unlock();
                    }
                    let secrecy = match lock.ready().await {
                        Ok(secrecy) => secrecy,
                        Err(err) => {
                            unlock();
                            if !err.is_empty() {
                                w.say(&plain(&err));
                            }
                            return;
                        }
                    };
                    // A save under way comes first, and none crosses the send.
                    let turn = keeper.turn().await;
                    let result = match attachments.checked().await {
                        Ok(files) => {
                            let draft = Draft {
                                attachments: files,
                                secrecy,
                                ..draft
                            };
                            match at {
                                Some(at) => w.schedule(draft, at).await.map(|()| json!({})),
                                None => w.core.call("send", draft.send_params()).await,
                            }
                        }
                        Err(err) => Err(err),
                    };
                    let done = if at.is_some() {
                        t("scheduled.saved")
                    } else {
                        t("folders.roles.sent")
                    };
                    match result {
                        Ok(result) => {
                            w.sends.set(w.sends.get() - 1);
                            w.toasts.add_toast(adw::Toast::new(done));
                            w.warn_undelivered(&result);
                            let bubbles = w.bubbles_of(&keeper);
                            match keeper.end(&turn).await {
                                Ok(()) => bubbles.iter().for_each(|b| b.set_visible(false)),
                                Err(err) => w.say(&because(
                                    &format!("{}. {}", done, t("composer.draftStillThere")),
                                    &err,
                                )),
                            }
                            drop(turn);
                            w.tabs.close_page(&page);
                            w.outbox_changed();
                            w.clone().reload_quiet();
                        }
                        Err(err) => {
                            // The message stays open, to send again.
                            drop(turn);
                            unlock();
                            keeper.failed_to_go(&err);
                            w.say(&send_failed(&err));
                        }
                    }
                });
            }
        };
        let send_now = Rc::new(send_now);
        let on_click = send_now.clone();
        send.connect_clicked(move |_| on_click(None));
        let later = crate::outbox::send_later_button(self, move |at| send_now(Some(at)));
        later.set_icon_name("pan-down-symbolic");
        later.remove_css_class("flat");
        send.bind_property("sensitive", &later, "sensitive")
            .sync_create()
            .build();
        sending.append(&later);
        crate::forms::submit_on_shortcut(&view, &send);

        // Set after the tab exists, so it takes the subject's name.
        subject.set_text(&draft.subject);
        if draft.to.is_empty() {
            to.entry.grab_focus();
        } else if draft.subject.is_empty() {
            subject.grab_focus();
        } else {
            body.grab_focus();
        }

        // Kept in Drafts from the first change on.
        keeper.follow(written, move |saved| match saved {
            Saved::Kept => note.set_label(t("composer.status.savedToDrafts")),
            Saved::Dropped => note.set_label(""),
            Saved::Failed(err) => {
                note.set_label(t("mobile.status.draftSaveFailed"));
                note.set_tooltip_text(Some(&err));
            }
        });
        let changed = {
            let keeper = Rc::downgrade(&keeper);
            move || {
                if let Some(keeper) = keeper.upgrade() {
                    keeper.changed();
                }
            }
        };
        let (locking, on_lock) = (Rc::downgrade(&keeper), changed.clone());
        lock.connect_changed(move |by_itself| {
            // Put on for the keys there are, it is no edit of a draft only
            // opened: saved for that, it would lose its formatting.
            let taken = by_itself && locking.upgrade().is_some_and(|keeper| keeper.take_lock());
            if !taken {
                on_lock();
            }
        });
        for row in [&to, &cc, &bcc] {
            let lock = Rc::downgrade(&lock);
            row.connect_changed(move || reroute(&lock));
        }

        let weak = Rc::downgrade(&lock);
        from.connect_selected_notify(move |_| reroute(&weak));
        for row in [&to, &cc, &bcc, &reply_to] {
            row.connect_changed(changed.clone());
        }
        let on_subject = changed.clone();
        subject.connect_changed(move |_| on_subject());

        let on_text = changed.clone();
        body.buffer().connect_changed(move |_| on_text());
        rich.connect_changed(changed.clone());
        attachments.connect_changed(changed.clone());
        // Another account signs with its own signature.
        let w = Rc::downgrade(self);
        let buffer = body.buffer();
        let chosen = Rc::downgrade(&keeper);
        let fields = [&to, &cc, &bcc, &reply_to].map(Rc::downgrade);
        let (reply_to_row, together) = (reply_to_row.downgrade(), Rc::downgrade(&together));
        let last = RefCell::new(senders[from.selected() as usize].account.clone());
        from.connect_selected_notify(move |from| {
            if let Some(keeper) = chosen.upgrade() {
                keeper.release();
            }
            let Some(w) = w.upgrade() else { return };
            let account = &senders[from.selected() as usize].account;
            // And has defaults of its own. Put in once that is settled: each
            // change has the message read.
            let mut trades = None;
            if last.replace(account.clone()) != *account
                && let Some(added) = &mut *added.borrow_mut()
                && let [Some(to), Some(cc), Some(bcc), Some(reply_to)] =
                    fields.each_ref().map(Weak::upgrade)
            {
                let defaults = defaults_of(account);
                let mut traded = Draft {
                    to: to.text(),
                    cc: cc.text(),
                    bcc: bcc.text(),
                    reply_to: reply_to.text(),
                    ..Draft::default()
                };
                added.trade(&defaults, &mut traded);
                trades = Some((traded, [cc, bcc, reply_to], defaults));
            }
            if let Some((traded, [cc, bcc, reply_to], defaults)) = trades {
                cc.replace(&traded.cc);
                bcc.replace(&traded.bcc);
                reply_to.replace(&traded.reply_to);
                if let Some(together) = together.upgrade() {
                    together.start_over();
                }
                if let Some(row) = reply_to_row.upgrade() {
                    let has = [&traded.reply_to, &defaults.reply_to];
                    let has = has.iter().any(|list| !list.trim().is_empty());
                    row.set_visible(row.is_visible() || has);
                }
            }
            let next = w.signature_of(account);
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            let old = signed.borrow().clone();
            if let Some(old) = old
                && old != next
                && let Some(text) = signature::swap(&text, &old, &next)
            {
                signed.replace(Some(next));
                rich.replace_text(&text);
                rich.show_signature(&w.signature_html_of(account));
            }
            changed();
        });
        if keeper.is_unsaved() {
            keeper.changed();
        }
        let adding = attachments.downgrade();
        self.look_after(Writing {
            place: view.upcast::<gtk::Widget>().downgrade(),
            keeper: Rc::new(RefCell::new(keeper)),
            pending: Rc::new(move || adding.upgrade().is_some_and(|files| files.is_pending())),
        });
        true
    }

    /// The same with its formatting.
    fn signature_html_of(&self, account: &str) -> String {
        self.accounts
            .borrow()
            .iter()
            .find(|known| str_of(known, "id") == account)
            .map(|known| signature::html_for(known, &self.app_signature.borrow()))
            .unwrap_or_default()
    }

    /// The text mail from `account` is signed with.
    pub fn signature_of(&self, account: &str) -> String {
        self.accounts
            .borrow()
            .iter()
            .find(|known| str_of(known, "id") == account)
            .map(|known| signature::text_for(known, &self.app_signature.borrow()))
            .unwrap_or_default()
    }

    /// Say something briefly: plain text, whatever is in it.
    pub fn say(&self, text: &str) {
        let toast = adw::Toast::new(text);
        toast.set_use_markup(false);
        self.show_toast(toast);
    }

    /// Shows a notice in the window in front.
    pub fn show_toast(&self, toast: adw::Toast) {
        match self.beside.front() {
            Some((_, toasts)) => toasts.add_toast(toast),
            None => self.toasts.add_toast(toast),
        }
    }

    pub async fn sure_to_discard(&self) -> bool {
        let ask = adw::AlertDialog::new(
            Some(t("scheduled.discardMessage")),
            Some(t("mobile.compose.discardDraftText")),
        );
        ask.add_responses(&[
            ("cancel", t("buttons.cancel")),
            ("discard", t("buttons.discard")),
        ]);
        ask.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        ask.set_close_response("cancel");
        ask.choose_future(Some(&self.front())).await == "discard"
    }

    /// Says who a sent message didn't reach: encrypted mail goes out once
    /// per Bcc, and some copies can be refused, or lost before the server
    /// confirmed them, after the rest went out.
    pub fn warn_undelivered(&self, result: &Value) {
        if let Some(text) = undelivered_warning(result) {
            self.say(&text);
        }
    }
}

/// An address mail can go out from.
#[derive(Clone)]
struct Sender {
    account: String,
    /// Empty for the account's own address.
    from: String,
    label: String,
    /// Whether its account's mail is written with formatting.
    formats: bool,
}

/// Every address of `accounts`: each one's own, then its aliases.
fn senders(accounts: &[Value]) -> Vec<Sender> {
    let mut senders = Vec::new();
    for account in accounts {
        let id = str_of(account, "id");
        let formats = account["conversation_html"] != false;
        let label = match str_of(account, "email") {
            email if email.is_empty() => str_of(account, "display_name"),
            email => email,
        };
        senders.push(Sender {
            account: id.clone(),
            from: String::new(),
            label,
            formats,
        });
        for alias in account["aliases"].as_array().into_iter().flatten() {
            let email = str_of(alias, "email");
            senders.push(Sender {
                account: id.clone(),
                label: named_address(&str_of(alias, "name"), &email),
                from: email,
                formats,
            });
        }
    }
    senders
}

/// Which of `senders` a message opens with: the one it says, in the account it
/// says, else in the one `shown`, else in the first. New mail that says none,
/// forwards included, has its account's default. A reply does say: empty is
/// the account's own address, which the mail it answers was sent to.
fn first_sender(
    accounts: &[Value],
    senders: &[Sender],
    draft: &Draft,
    shown: &str,
    addressed: bool,
) -> usize {
    let has = |id: &str| accounts.iter().any(|account| str_of(account, "id") == id);
    let account = [draft.account.as_str(), shown]
        .into_iter()
        .find(|id| !id.is_empty() && has(id))
        .map_or_else(|| senders[0].account.clone(), str::to_string);
    // One picked for an account that can't send is not this one's.
    let says = account == draft.account && (addressed || draft.answers || !draft.from.is_empty());
    let from = if says {
        draft.from.clone()
    } else {
        let known = accounts.iter().find(|known| str_of(known, "id") == account);
        known.map(default_from).unwrap_or_default()
    };
    let find = |from: &str| {
        senders
            .iter()
            .position(|one| one.account == account && one.from.eq_ignore_ascii_case(from))
    };
    find(&from).or_else(|| find("")).unwrap_or(0)
}

/// Who a send missed, apart from who may have it already: sending those
/// again could deliver a duplicate.
fn undelivered_warning(result: &Value) -> Option<String> {
    let list = |key: &str| -> Vec<&str> {
        result[key]
            .as_array()
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    };
    let (missed, unconfirmed) = (list("undelivered"), list("unconfirmed"));
    let mut parts = Vec::new();
    if !missed.is_empty() {
        parts.push(tf(
            "compose.toast.notDeliveredTo",
            &[("addresses", &missed.join(", "))],
        ));
    }
    if !unconfirmed.is_empty() {
        parts.push(tf(
            "compose.toast.deliveryUnconfirmedTo",
            &[("addresses", &unconfirmed.join(", "))],
        ));
    }
    (!parts.is_empty()).then(|| parts.join(". "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_copies_are_counted() {
        assert_eq!(copies_label(false, 0), "Cc/Bcc");
        assert_eq!(copies_label(false, 2), "Cc/Bcc (2)");
        assert_eq!(copies_label(true, 2), "Hide Cc/Bcc");
    }

    #[test]
    fn a_reply_keeps_to_the_alias_it_was_sent_to() {
        let account = json!({
            "email": "ann@a.test",
            "aliases": [{ "email": "Sales@a.test" }, { "email": "desk@a.test" }],
        });
        let to = |to: &str| json!({ "to": to, "outgoing": false });
        let alias = |messages: &[Value]| answering_alias(&account, messages);
        assert_eq!(alias(&[to("Sales <sales@a.test>")]), "Sales@a.test");
        assert_eq!(alias(&[to("ann@a.test, sales@a.test")]), "");
        assert_eq!(alias(&[to("list@b.test")]), "");
        // What was answered before goes on from the same address.
        let sent = json!({ "outgoing": true, "from_addr": "desk@a.test" });
        assert_eq!(alias(&[sent, to("sales@a.test")]), "desk@a.test");
        let sent = json!({ "outgoing": true, "from_addr": "ann@a.test" });
        assert_eq!(alias(&[sent, to("sales@a.test")]), "");
        // Not one that hasn't been sent.
        let unsent = json!({ "outgoing": true, "unsent": true, "from_addr": "desk@a.test" });
        assert_eq!(alias(&[to("sales@a.test"), unsent]), "Sales@a.test");
    }

    #[test]
    fn a_reply_to_no_address_of_the_account_goes_out_from_its_default() {
        let account = |aliases: &[&str]| {
            let aliases: Vec<Value> = aliases.iter().map(|a| json!({ "email": a })).collect();
            json!({
                "email": "ann@a.test",
                "aliases": aliases,
                "compose_defaults": { "from": "desk@a.test" },
            })
        };
        let to = |to: &str| [json!({ "to": to, "outgoing": false })];
        let two = account(&["desk@a.test", "ann@b.test"]);
        assert_eq!(answering_alias(&two, &to("list@c.test")), "desk@a.test");
        assert_eq!(answering_alias(&two, &to("ann@a.test")), "");
        // The only one at a domain it went to, unless there are more.
        assert_eq!(answering_alias(&two, &to("all@B.test")), "ann@b.test");
        assert_eq!(answering_alias(&two, &to("all@a.test")), "desk@a.test");
        let one = json!({ "email": "ann@a.test", "aliases": [{ "email": "x@b.test" }],
            "compose_defaults": { "from": "x@b.test" } });
        assert_eq!(answering_alias(&one, &to("all@a.test")), "");
    }

    #[test]
    fn a_message_opens_with_the_address_it_is_to_go_out_from() {
        let accounts = [
            json!({ "id": "ann", "email": "ann@a.test", "aliases": [{ "email": "desk@a.test" }],
                "compose_defaults": { "from": "desk@a.test" } }),
            json!({ "id": "bo", "email": "bo@b.test", "aliases": [{ "email": "x@b.test" }] }),
        ];
        let senders = senders(&accounts);
        let opens = |account: &str, from: &str, answers, shown: &str, addressed| {
            let draft = Draft {
                account: account.into(),
                from: from.into(),
                answers,
                ..Draft::default()
            };
            let sender = &senders[first_sender(&accounts, &senders, &draft, shown, addressed)];
            (sender.account.clone(), sender.from.clone())
        };
        let is = |account: &str, from: &str| (account.to_string(), from.to_string());
        // New mail, where nothing says otherwise.
        assert_eq!(opens("", "", false, "", false), is("ann", "desk@a.test"));
        assert_eq!(opens("", "", false, "bo", false), is("bo", ""));
        assert_eq!(
            opens("ann", "", false, "bo", false),
            is("ann", "desk@a.test")
        );
        // The account's own, spelled out.
        assert_eq!(opens("ann", "ann@a.test", false, "", false), is("ann", ""));
        // A reply to what came to its own address, and a draft left with it.
        assert_eq!(opens("ann", "", true, "", false), is("ann", ""));
        assert_eq!(opens("ann", "", false, "", true), is("ann", ""));
        assert_eq!(
            opens("bo", "X@b.test", true, "", false),
            is("bo", "x@b.test")
        );
        // An account that can't send, and an alias that is gone.
        assert_eq!(
            opens("cy", "c@c.test", true, "", false),
            is("ann", "desk@a.test")
        );
        assert_eq!(opens("bo", "gone@b.test", true, "", false), is("bo", ""));
    }

    #[test]
    fn a_copy_goes_out_from_where_the_message_did() {
        let account = json!({ "email": "Ann@a.test", "aliases": [{ "email": "desk@a.test" }] });
        let from = |from: &str| sent_from(&account, &json!({ "from_addr": from }));
        assert_eq!(from("ann@A.test"), "Ann@a.test");
        assert_eq!(from("DESK@a.test"), "desk@a.test");
        assert_eq!(from("bo@b.test"), "");
        assert_eq!(from(""), "");
    }

    #[test]
    fn a_mail_of_html_alone_is_quoted_and_forwarded_with_its_text() {
        let message = json!({
            "id": "m", "from_addr": "bo@b.test", "subject": "Plans", "date": 0,
            "body": " \n", "body_html": "<p>Only <b>in HTML</b></p>", "outgoing": false,
        });
        let messages = [message];
        assert!(reply_quote(&messages).ends_with("> Only in HTML"));
        assert!(forwarded_body(&messages[0]).ends_with("\n\nOnly in HTML"));
    }

    #[test]
    fn a_passage_is_quoted_without_the_blank_lines_around_it() {
        assert_eq!(passage_quote("\n\nHi \n\nthere\r\n \n"), "> Hi\n>\n> there");
        assert_eq!(passage_quote(" \n\u{a0}\n"), "");
    }

    #[test]
    fn named_address_survives_splitting() {
        for name in ["Weber, Carl", r#"Bob "The Boss""#, r"Al \", "carl@work"] {
            let entry = named_address(name, "carl@a.test");
            assert_eq!(split_addresses(&entry), vec![entry.clone()]);
            assert_eq!(address_name(&entry), name);
            assert_eq!(bare_address(&entry), "carl@a.test");
        }
        assert_eq!(named_address("Carl", "carl@a.test"), "Carl <carl@a.test>");
        assert_eq!(named_address(" ", "carl@a.test"), "carl@a.test");
        assert_eq!(named_address("Carl@A.test", "carl@a.test"), "carl@a.test");
    }

    #[test]
    fn splits_addresses_as_the_core_does() {
        assert_eq!(
            split_addresses("Ann <ann@a.test>; \"Lee; Bo\" <bo@a.test>;cy@a.test di@a.test, "),
            [
                "Ann <ann@a.test>",
                "\"Lee; Bo\" <bo@a.test>",
                "cy@a.test",
                "di@a.test"
            ]
        );
        assert_eq!(
            split_addresses("Ann Lee <a@a.test>"),
            ["Ann Lee <a@a.test>"]
        );
        assert_eq!(
            split_addresses("a@a.test <b@a.test>"),
            ["a@a.test <b@a.test>"]
        );
    }

    #[test]
    fn splits_pasted_cells_and_lines() {
        assert_eq!(
            split_addresses("a@a.test\nb@a.test\tc@a.test\r\n"),
            ["a@a.test", "b@a.test", "c@a.test"]
        );
    }

    #[test]
    fn a_reply_quotes_what_it_answers() {
        let mut message = json!({
            "from_name": "Ann Example",
            "from_addr": "ann@example.org",
            "date": 1_700_000_000,
            "body": "Hello\n\nSee you\n",
        });
        let quote = reply_quote(std::slice::from_ref(&message));
        let (said, lines) = quote.split_once('\n').unwrap();
        assert!(
            said.starts_with("On ") && said.ends_with(", Ann Example <ann@example.org> wrote:")
        );
        assert_eq!(lines, "> Hello\n>\n> See you");
        assert_eq!(with_quote("Yes\n", &quote), format!("Yes\n\n{quote}"));
        assert_eq!(with_quote("Yes\n", ""), "Yes\n");
        // What came encrypted isn't quoted.
        message["crypto"] = json!({ "encrypted": true });
        assert_eq!(reply_quote(&[message]), "");
        assert_eq!(reply_quote(&[json!({ "body": " " })]), "");
    }

    #[test]
    fn a_chosen_message_is_quoted_without_what_it_quotes() {
        let message = json!({
            "from_name": "Ann", "from_addr": "ann@x.org", "date": 0,
            "body": "Yés.\n\nOn Monday, Bob wrote:\n> Lunch?", "body_quote_start": 6,
        });
        let quote = reply_quote(&[without_quoted_tail(&message)]);
        assert!(quote.ends_with("wrote:\n> Yés."), "{quote}");
        // One with nothing of its own is quoted as it is.
        let message = json!({ "body": "> Lunch?", "body_quote_start": 0 });
        assert_eq!(without_quoted_tail(&message), message);
    }

    #[test]
    fn splits_addresses_around_escaped_quotes_in_names() {
        let list = r#""Bob \"The, Boss\"" <bob@a.test>, "Al \\" <al@a.test>, "Cy \"Jr." <cy@a.test>, Di <di@a.test>"#;
        assert_eq!(
            split_addresses(list),
            [
                r#""Bob \"The, Boss\"" <bob@a.test>"#,
                r#""Al \\" <al@a.test>"#,
                r#""Cy \"Jr." <cy@a.test>"#,
                "Di <di@a.test>",
            ]
        );
        assert_eq!(
            address_name(r#""Bob \"The, Boss\"" <bob@a.test>"#),
            r#"Bob "The, Boss""#
        );
        assert_eq!(address_name(r#""Al \\" <al@a.test>"#), r"Al \");
    }

    #[test]
    fn reply_all_offers_who_a_plain_reply_leaves_out() {
        let messages = [json!({
            "reply": {
                "to": "Ann <ann@a.test>",
                "cc": "\"Lee, Bo\" <bo@a.test>",
                "all_to": "Ann <ann@a.test>, Cy <CY@a.test>",
                "all_cc": "\"Lee, Bo\" <bo@a.test>, dee@a.test",
                "all_adds_recipients": true,
            }
        })];
        assert_eq!(
            reply_all_extras(&messages),
            ["Cy <CY@a.test>", "dee@a.test"]
        );
        assert_eq!(
            cc_with("\"Lee, Bo\" <bo@a.test>", &["dee@a.test".to_string()]),
            "\"Lee, Bo\" <bo@a.test>, dee@a.test"
        );
        assert_eq!(cc_with("", &["dee@a.test".to_string()]), "dee@a.test");
    }

    #[test]
    fn nobody_more_when_reply_all_adds_no_one() {
        let messages = [
            json!({ "reply": { "to": "Ann <ann@a.test>", "all_to": "Ann <ann@a.test>, Cy <cy@a.test>", "all_adds_recipients": false } }),
        ];
        assert!(reply_all_extras(&messages).is_empty());
    }

    #[test]
    fn address_lists_read_by_name() {
        assert_eq!(summarize_addresses("\"Lee, Bo\" <bo@a.test>"), "Lee, Bo");
        assert_eq!(
            summarize_addresses("Ann <a@a.test>, b@a.test, C <c@a.test>, D <d@a.test>"),
            "Ann, b@a.test +2"
        );
    }

    #[test]
    fn tells_refused_copies_from_unconfirmed_ones() {
        assert_eq!(undelivered_warning(&json!({ "ok": true })), None);
        let text = undelivered_warning(&json!({
            "undelivered": ["a@example.com"],
            "unconfirmed": ["b@example.com"],
        }))
        .unwrap();
        assert!(
            text.starts_with("Sent, but not delivered to a@example.com. Delivery to b@example.com")
        );
    }

    fn received(id: &str, from: &str, accepts: bool) -> Value {
        json!({
            "message_id": id,
            "from_addr": from,
            "outgoing": false,
            "reply": { "to": from, "cc": "", "accepts_replies": accepts },
        })
    }

    #[test]
    fn reply_answers_latest_message_that_takes_replies() {
        let messages = [
            received("<a@x>", "ann@x.com", true),
            json!({ "message_id": "<b@me>", "outgoing": true }),
            received("<c@x>", "no-reply@x.com", false),
        ];
        let draft = Draft::reply("acc", &messages, "Plans");
        assert_eq!(draft.to, "ann@x.com");
        assert_eq!(draft.in_reply_to, "<a@x>");
        assert_eq!(draft.subject, "Re: Plans");
        assert_eq!(draft.account, "acc");
    }

    #[test]
    fn reply_skips_drafts_and_falls_back_to_own_message() {
        let mut draft = received("<d@me>", "ann@x.com", true);
        draft["folder_role"] = json!("drafts");
        let own =
            json!({ "message_id": "<b@me>", "outgoing": true, "reply": { "to": "bob@x.com" } });
        let messages = [own, draft];
        assert_eq!(reply_target(&messages).unwrap()["message_id"], "<b@me>");
    }

    #[test]
    fn reply_links_whole_ancestry() {
        let mut parent = received("<c@x>", "ann@x.com", true);
        parent["references"] = json!("<a@x> <b@x>");
        let draft = Draft::reply("acc", &[parent], "Re: Plans");
        assert_eq!(draft.references, "<a@x> <b@x> <c@x>");
        assert_eq!(draft.subject, "Re: Plans");
    }

    #[test]
    fn forward_keeps_headers_and_body() {
        let message = json!({
            "from_name": "Ann",
            "from_addr": "ann@x.com",
            "to": "me@y.com",
            "subject": "Plans",
            "body": "See you.",
            "date": 0,
        });
        let draft = Draft::forward("acc", &[message], "Plans");
        assert_eq!(draft.subject, "Fwd: Plans");
        assert!(draft.to.is_empty());
        assert!(draft.body.contains(FORWARDED_MESSAGE_MARKER));
        assert!(draft.body.contains("From: Ann <ann@x.com>"));
        assert!(draft.body.contains("To: me@y.com"));
        assert!(!draft.body.contains("Cc:"));
        assert!(draft.body.ends_with("See you."));
    }

    #[test]
    fn forward_says_which_message_to_mark() {
        let message = json!({ "message_id": "<a@x>", "account_id": "ann", "body": "Hi" });
        let draft = Draft::forward("bob", &[message], "x");
        assert_eq!(draft.send_params()["forwards"], "<a@x>");
        assert_eq!(draft.send_params()["forwards_account"], "ann");
        let unknown = Draft::forward("bob", &[json!({ "body": "Hi" })], "x");
        assert!(unknown.send_params().get("forwards").is_none());
    }

    #[test]
    fn forward_keeps_the_formatting_below_the_headers() {
        let message = json!({
            "from_addr": "ann@x.com",
            "body": "See you.",
            "body_html": "<html><body><p>See <b>you</b>.</p></body></html>",
        });
        let draft = Draft::forward("acc", std::slice::from_ref(&message), "Plans");
        let (formatted, dropped) = with_forwarded_formatting(&message, draft.clone());
        assert!(!dropped);
        assert_eq!(formatted.body, draft.body);
        let lines = formatted.rich.unwrap();
        assert_eq!(crate::rich::plain(&lines), draft.body);
        assert!(lines.last().unwrap().iter().any(|run| run.marks.bold));
        // Below a signature, it is that much further down.
        let whole = signature::sign(&draft.body, "Ännchen");
        assert_eq!(
            moved_down(&draft.body, &whole),
            "\n\nÄnnchen".chars().count() as i32
        );

        let table = json!({ "body": "x", "body_html": "<table><tr><td>x</td></tr></table>" });
        let plain = Draft::forward("acc", std::slice::from_ref(&table), "x");
        let (same, dropped) = with_forwarded_formatting(&table, plain.clone());
        assert!(dropped);
        assert_eq!(same, plain);
    }

    #[test]
    fn forward_takes_latest_message_even_own_or_no_reply() {
        let thread = [
            json!({ "from_addr": "ann@x.com", "body": "first" }),
            json!({ "from_addr": "me@y.com", "outgoing": true, "body": "mine" }),
            json!({ "from_addr": "me@y.com", "folder_role": "drafts", "body": "draft" }),
        ];
        assert!(Draft::forward("acc", &thread, "x").body.ends_with("mine"));
        let notice = [
            json!({ "from_addr": "ann@x.com", "body": "first" }),
            json!({
                "from_addr": "noreply@x.com",
                "reply": { "accepts_replies": false },
                "body": "notice",
            }),
        ];
        assert!(Draft::forward("acc", &notice, "x").body.ends_with("notice"));
    }

    #[test]
    fn a_send_the_server_never_confirmed_is_told_apart() {
        let lost = "smtp send: SMTP delivery could not be confirmed: io: incomplete";
        assert!(is_unconfirmed(lost));
        assert!(!send_failed(lost).contains("incomplete"));
        assert!(!is_unconfirmed("smtp send: permanent: bad address"));
        assert!(send_failed("bad address").contains("bad address"));
    }

    #[test]
    fn only_mail_accounts_send() {
        assert!(sendable(
            &json!({ "id": "ann@x.com", "provider": "custom" })
        ));
        assert!(!sendable(&json!({ "id": "feeds", "provider": "rss" })));
        assert!(!sendable(&json!({ "id": "local" })));
        assert!(!sendable(
            &json!({ "id": "a@x.com", "needs_reconnect": true })
        ));
    }

    #[test]
    fn forward_leaves_out_unconfirmed_decrypted_mail() {
        let message = json!({
            "body": "secret",
            "crypto": { "encrypted": true, "trust": "unconfirmed" },
        });
        assert!(Draft::forward("acc", &[message], "x").body.is_empty());
    }
}
