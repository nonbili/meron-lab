//! What this app asks of the core, as a Meron server takes it. The app speaks
//! the core's own protocol; a server offers the commands of Meron's web page,
//! which name the same things by other names. Kept apart from the connection
//! (server.rs), so it can be tested without one.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};

/// Asked of this computer's core whatever is open: the store and keyring that
/// are its own, and what has nothing to do with whose mail is shown.
pub fn is_local(method: &str) -> bool {
    ["store.", "server.", "translate.", "eml."]
        .iter()
        .any(|kind| method.starts_with(kind))
        || method == "changelog.fetch"
}

/// The server's name for a method.
pub fn command(method: &str) -> &str {
    match method {
        "messages.recent" | "messages.unifiedRecent" => "mail.threadList",
        "messages.thread" => "mail.threadRead",
        "messages.markRead" => "mail.markRead",
        "messages.markStarred" => "mail.markStarred",
        "messages.archive" => "mail.archive",
        "messages.delete" => "mail.delete",
        "messages.markAllRead" | "messages.markAllReadUnified" => "mail.markAllRead",
        "folders.list" => "mail.folderList",
        "folders.create" => "mail.folderCreate",
        "folders.rename" => "mail.folderRename",
        "folders.delete" => "mail.folderDelete",
        "send" => "mail.send",
        "save_draft" => "mail.saveDraft",
        "discard_draft" => "mail.discardDraft",
        "account.connect" => "account.addPassword",
        other => other,
    }
}

/// A conversation's id, or a single message's, from the core's names for it.
fn thread_id(params: &Value) -> String {
    let text = |key: &str| params[key].as_str().unwrap_or_default();
    if !text("thread_id").is_empty() {
        return text("thread_id").to_string();
    }
    let (account, key) = (text("account"), text("thread_key"));
    let folder = match text("folder") {
        "" => "INBOX",
        folder => folder,
    };
    let uid = params["uid"].as_u64().or(params["uids"][0].as_u64());
    let end = match (key.strip_prefix("uid:"), uid) {
        (Some(uid), _) => uid.to_string(),
        (None, Some(uid)) if key.is_empty() => uid.to_string(),
        _ => format!("t.{}", URL_SAFE_NO_PAD.encode(key)),
    };
    format!("{account}#{folder}#{end}")
}

/// `params` as the server's command takes them. `known` says whether an
/// account is on the server already, and `session` tells this run of the app
/// from its others.
pub fn params(method: &str, params: Value, known: impl Fn(&str) -> bool, session: &str) -> Value {
    let mut to = Map::new();
    // Copied under its name there.
    let take = |to: &mut Map<String, Value>, names: &[(&str, &str)]| {
        for (from, name) in names {
            if !params[*from].is_null() {
                to.insert(name.to_string(), params[*from].clone());
            }
        }
    };
    match method {
        "messages.recent" | "messages.unifiedRecent" => {
            to.insert("account_id".into(), json!("unified"));
            // Asked for unless turned off, where the server's is the reverse.
            to.insert("refresh".into(), json!(true));
            let names = [
                ("account", "account_id"),
                ("folder", "folder_id"),
                ("folder_role", "folder_role"),
                ("query", "query"),
                ("scope", "scope"),
                ("filter", "filter"),
                ("attachments", "attachments"),
                ("before_cursor", "before_cursor"),
                ("limit", "limit"),
                ("refresh", "refresh"),
            ];
            take(&mut to, &names);
        }
        "messages.thread" => {
            to.insert("thread_id".into(), json!(thread_id(&params)));
            let names = ["limit", "before_cursor", "for_print"].map(|name| (name, name));
            take(&mut to, &names);
        }
        "messages.markRead" | "messages.markStarred" | "messages.delete" | "messages.archive" => {
            to.insert("thread_id".into(), json!(thread_id(&params)));
            if let Some(uids) = params["uids"].as_array() {
                let mut ids: Vec<String> = uids.iter().map(Value::to_string).collect();
                if ids.is_empty() {
                    // None is meant, but an empty list means the whole
                    // conversation there: an id that names nothing, nothing.
                    ids.push("none".into());
                }
                to.insert("message_ids".into(), json!(ids));
            }
            take(&mut to, &[("seen", "seen"), ("starred", "starred")]);
        }
        "messages.markAllRead" | "messages.markAllReadUnified" => {
            to.insert("account_id".into(), json!("unified"));
            take(
                &mut to,
                &[("account", "account_id"), ("folder", "folder_id")],
            );
        }
        "folders.list" => {
            to.insert("refresh".into(), json!(true));
            take(
                &mut to,
                &[("account", "account_id"), ("refresh", "refresh")],
            );
        }
        "folders.create" | "folders.rename" | "folders.delete" => take(
            &mut to,
            &[
                ("account", "account_id"),
                ("folder", "folder_id"),
                ("name", "name"),
            ],
        ),
        "discard_draft" => take(
            &mut to,
            &[("account", "account_id"), ("draft_id", "draft_id")],
        ),
        "account.remove" => take(&mut to, &[("account", "id")]),
        "account.connect" => {
            // Named, it is one to connect again.
            if params["id"].as_str().is_some_and(known) {
                take(&mut to, &[("id", "id")]);
            }
            let names = [
                ("host", "imap_host"),
                ("port", "imap_port"),
                ("user", "username"),
                ("email", "email"),
                ("password", "password"),
                ("display_name", "display_name"),
                ("sender_name", "sender_name"),
                ("tls", "tls"),
                ("starttls", "starttls"),
                ("smtp_host", "smtp_host"),
                ("smtp_port", "smtp_port"),
                ("smtp_tls", "smtp_tls"),
                ("smtp_starttls", "smtp_starttls"),
                ("cert_pin", "cert_pin"),
                ("smtp_cert_pin", "smtp_cert_pin"),
            ];
            take(&mut to, &names);
        }
        "send" | "save_draft" => {
            to = params.as_object().cloned().unwrap_or_default();
            if let Some(account) = to.remove("account") {
                to.insert("account_id".into(), account);
            }
        }
        "app.prefsSet" => {
            to = params.as_object().cloned().unwrap_or_default();
            // Its writes are numbered from one again each time the app runs.
            to.insert("session".into(), json!(session));
        }
        _ => return params,
    }
    Value::Object(to)
}

/// The server's `answer` as the core gives it.
pub fn answer(method: &str, mut answer: Value) -> Value {
    if !method.starts_with("folders.") {
        return answer;
    }
    for folder in answer["folders"].as_array_mut().into_iter().flatten() {
        // The core names a folder by `name`, and shows its `display_name`.
        let (wire, shown) = (folder["id"].take(), folder["name"].take());
        folder["display_name"] = shown;
        folder["name"] = wire.clone();
        folder["id"] = wire;
    }
    answer
}

/// What stands for the answer to `method` where the server doesn't offer it:
/// nothing there, for what the app reads on its own. None for what the user
/// asked for, who is to hear it can't be done.
pub fn without(method: &str) -> Option<Value> {
    Some(match method {
        "watch.start" | "watch.stop" => json!({ "ok": true }),
        "sync.status" => json!({ "enabled": false }),
        "scheduled.list" => json!({ "items": [] }),
        "chat.accounts" => json!({ "services": [], "accounts": [] }),
        "chat.list" => json!({ "chats": [], "folders": [] }),
        "caldav.accounts" | "googleTasks.accounts" | "carddav.accounts" => {
            json!({ "accounts": [] })
        }
        "caldav.calendars" => json!({ "calendars": [] }),
        "carddav.cardsFor" => json!({ "cards": [] }),
        "reminders.list" => json!({ "reminders": [] }),
        "pgp.keys.forRecipients" => {
            json!({ "enabled": false, "own_key_unusable": false, "missing": [] })
        }
        "pgp.reply.encrypted" => json!({ "encrypted": false }),
        _ => return None,
    })
}

/// How long a method may take, a little longer than the server gives it: one
/// given up on early would read as failed, and be sent again.
pub fn patience(method: &str) -> std::time::Duration {
    let seconds = match command(method) {
        "mail.send" | "mail.react" | "invite.respond" => 31 * 60,
        "chat.download" | "chat.forward" => 11 * 60,
        _ => 150,
    };
    std::time::Duration::from_secs(seconds)
}

/// The list of files `method` takes, by path on this computer.
pub fn files_in(method: &str) -> Option<&'static str> {
    match command(method) {
        "mail.send" | "mail.saveDraft" | "scheduled.create" => Some("attachments"),
        "chat.send" => Some("files"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(method: &str, given: Value) -> (&str, Value) {
        let known = |id: &str| id == "ann";
        (command(method), params(method, given, known, "run-1"))
    }

    #[test]
    fn lists_are_asked_by_the_servers_names() {
        let (command, params) = asked(
            "messages.recent",
            json!({ "account": "ann", "folder": "Work", "group": true, "limit": 50,
                "query": "", "refresh": false }),
        );
        assert_eq!(command, "mail.threadList");
        assert_eq!(
            params,
            json!({ "account_id": "ann", "folder_id": "Work", "limit": 50, "query": "",
                "refresh": false })
        );
        // Fetched too, unless told not to, as the core does.
        let (_, params) = asked("messages.unifiedRecent", json!({ "folder_role": "sent" }));
        assert_eq!(
            params,
            json!({ "account_id": "unified", "folder_role": "sent", "refresh": true })
        );
        let (_, params) = asked("messages.unifiedRecent", json!({ "account": "view:a" }));
        assert_eq!(params["account_id"], "view:a");
    }

    #[test]
    fn a_conversation_goes_by_its_id() {
        let of = json!({ "account": "ann", "folder": "INBOX", "thread_key": "k1#Todo" });
        let (_, read) = asked("messages.thread", of.clone());
        // As the core has it (organize.rs).
        assert_eq!(read, json!({ "thread_id": "ann#INBOX#t.azEjVG9kbw" }));
        let mut seen = of;
        seen["folder"] = json!("Sent");
        seen["uids"] = json!([7, 8]);
        seen["seen"] = json!(true);
        assert_eq!(
            asked("messages.markRead", seen),
            (
                "mail.markRead",
                json!({ "thread_id": "ann#Sent#t.azEjVG9kbw", "message_ids": ["7", "8"],
                    "seen": true })
            )
        );
        let one = json!({ "account": "ann", "folder": "INBOX", "thread_key": "uid:12" });
        let (command, one) = asked("messages.delete", one);
        assert_eq!(
            (command, &one["thread_id"]),
            ("mail.delete", &json!("ann#INBOX#12"))
        );
    }

    /// No message named is none meant, not the whole conversation.
    #[test]
    fn an_empty_choice_stays_empty() {
        let none = json!({ "account": "ann", "folder": "INBOX", "thread_key": "k", "uids": [] });
        let (_, params) = asked("messages.delete", none);
        // Not empty, which the server reads as all of it.
        assert_eq!(params["message_ids"], json!(["none"]));
    }

    #[test]
    fn an_account_is_added_or_connected_again() {
        let given = |id: &str| {
            json!({ "id": id, "host": "imap.example.com", "port": 993, "user": "ann",
                "password": "x", "provider": "custom" })
        };
        let (command, added) = asked("account.connect", given("bob"));
        assert_eq!(command, "account.addPassword");
        assert_eq!(
            added,
            json!({ "imap_host": "imap.example.com", "imap_port": 993, "username": "ann",
                "password": "x" })
        );
        assert_eq!(asked("account.connect", given("ann")).1["id"], "ann");
        assert_eq!(
            asked("account.remove", json!({ "account": "ann" })).1,
            json!({ "id": "ann" })
        );
    }

    #[test]
    fn what_has_one_name_goes_as_it_is() {
        let given = json!({ "thread_id": "ann#INBOX#12", "add": ["work"] });
        assert_eq!(
            asked("mail.setTags", given.clone()),
            ("mail.setTags", given)
        );
        let sent = asked("send", json!({ "account": "ann", "to": "b@example.com" }));
        assert_eq!(
            sent,
            (
                "mail.send",
                json!({ "account_id": "ann", "to": "b@example.com" })
            )
        );
        let set = asked("app.prefsSet", json!({ "key": "a", "value": 1, "seq": 1 }));
        assert_eq!(set.1["session"], "run-1");
    }

    #[test]
    fn folders_read_as_the_cores() {
        let listed = json!({ "folders": [{ "id": "Entw&APw-rfe", "name": "Entwürfe",
            "role": "drafts", "unread": 1 }] });
        let folders = answer("folders.list", listed.clone());
        assert_eq!(
            folders["folders"][0],
            json!({ "id": "Entw&APw-rfe", "name": "Entw&APw-rfe", "display_name": "Entwürfe",
                "role": "drafts", "unread": 1 })
        );
        assert_eq!(answer("mail.threadList", listed.clone()), listed);
    }

    #[test]
    fn the_store_and_keyring_are_this_computers() {
        for method in [
            "store.openNewer",
            "server.tokenGet",
            "translate.tokenSet",
            "eml.read",
        ] {
            assert!(is_local(method), "{method}");
        }
        for method in ["account.list", "mail.sync", "send"] {
            assert!(!is_local(method), "{method}");
        }
    }
}
