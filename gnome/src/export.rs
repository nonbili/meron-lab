//! Exporting a folder: every message the server has in it, not only those on
//! this computer, each as an .eml file in a folder the user picks.

use super::{Window, ask};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// How many messages are asked for at once, as in Meron: few enough that the
/// count moves and canceling is quick.
const BATCH: usize = 10;

/// After this many failures in a row the connection is taken to be gone.
const FAILURES: usize = 3;

/// `text` with its encoded words ("=?utf-8?q?…?=") read, as RFC 2047 has it.
fn decoded(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    // Space between two encoded words isn't part of either.
    let mut after_word = false;
    while let Some(at) = rest.find("=?") {
        let (before, word) = rest.split_at(at);
        if !(after_word && before.trim().is_empty()) {
            out.push_str(before);
        }
        match encoded_word(word) {
            Some((read, length)) => {
                out.push_str(&read);
                rest = &word[length..];
                after_word = true;
            }
            None => {
                out.push_str("=?");
                rest = &word[2..];
                after_word = false;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The encoded word `text` begins with, and how long it is there.
fn encoded_word(text: &str) -> Option<(String, usize)> {
    let mut parts = text.strip_prefix("=?")?.splitn(4, '?');
    let (charset, how, data) = (parts.next()?, parts.next()?, parts.next()?);
    parts.next()?.strip_prefix('=')?;
    // GLib takes no text with a NUL in it.
    if charset.contains('\0') || data.contains('\0') {
        return None;
    }
    let length = 2 + charset.len() + 1 + how.len() + 1 + data.len() + 2;
    let bytes = match how {
        "b" | "B" => glib::base64_decode(data),
        "q" | "Q" => unquoted(data)?,
        _ => return None,
    };
    // A language may follow the charset, after a "*".
    let charset = charset.split('*').next().unwrap_or_default();
    let read = match glib::convert(&bytes, "UTF-8", charset) {
        Ok((read, _)) => String::from_utf8_lossy(&read).into_owned(),
        Err(_) => String::from_utf8_lossy(&bytes).into_owned(),
    };
    Some((read, length))
}

fn unquoted(data: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut rest = data.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'_' => b' ',
            b'=' => {
                let digit = |byte: u8| char::from(byte).to_digit(16);
                (digit(rest.next()?)? * 16 + digit(rest.next()?)?) as u8
            }
            other => other,
        });
    }
    Some(bytes)
}

/// The header called `name` of a message, its lines put together.
fn header(head: &str, name: &str) -> Option<String> {
    let mut lines = head.lines();
    while let Some(line) = lines.next() {
        if line.is_empty() {
            return None;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case(name) {
            continue;
        }
        let mut value = value.trim().to_string();
        for more in lines.by_ref() {
            if !more.starts_with([' ', '\t']) {
                break;
            }
            value.push(' ');
            value.push_str(more.trim());
        }
        return Some(value);
    }
    None
}

/// What a message's file is called: its day and its subject, as in Meron.
fn name_of(raw: &[u8]) -> String {
    // Headers are at the start; a long message isn't read for them.
    let head = String::from_utf8_lossy(&raw[..raw.len().min(64 * 1024)]);
    let subject = decoded(&header(&head, "subject").unwrap_or_default());
    let subject = match subject.trim() {
        "" => "message",
        subject => subject,
    };
    let sent = header(&head, "date")
        .and_then(|date| chrono::DateTime::parse_from_rfc2822(date.trim()).ok());
    let name = match sent {
        Some(sent) => format!("{} {subject}", sent.format("%Y-%m-%d")),
        None => subject.to_string(),
    };
    ask::file_name(&name, "eml")
}

/// Move the messages fetched to `from` into `to`, each under its own name. How
/// many were, and what stopped it before the rest.
fn put(from: &Path, uids: &[u64], to: &Path) -> (usize, Option<String>) {
    for (done, uid) in uids.iter().enumerate() {
        if let Err(err) = put_one(from, *uid, to) {
            return (done, Some(err));
        }
    }
    (uids.len(), None)
}

fn put_one(from: &Path, uid: u64, to: &Path) -> Result<(), String> {
    let path = from.join(format!("{uid}.eml"));
    let raw = std::fs::read(&path).map_err(|err| err.to_string())?;
    let name = name_of(&raw);
    let free = crate::message_window::free_path(to, &name)
        // Very many alike: its number tells it apart.
        .unwrap_or_else(|| to.join(format!("{uid} {name}")));
    ask::write_whole(&free, &raw, true).map_err(|err| err.to_string())?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// How an export ended.
struct Exported {
    done: usize,
    skipped: usize,
    canceled: bool,
}

impl Window {
    /// Export every message of a folder, called `name`.
    pub fn export_folder(self: &Rc<Self>, account: &str, folder: &str, name: &str) {
        if self.exporting.replace(true) {
            return self.say("An export is already running");
        }
        let w = self.clone();
        let (account, folder, name) = (account.to_string(), folder.to_string(), name.to_string());
        glib::spawn_future_local(async move {
            let result = w.export_to_picked(&account, &folder, &name).await;
            w.exporting.set(false);
            match result {
                Ok(None) => {}
                Ok(Some(end)) if end.canceled => {
                    w.say(&format!("Export canceled after {} messages", end.done))
                }
                Ok(Some(end)) if end.skipped > 0 => w.say(&format!(
                    "{} messages exported, {} skipped",
                    end.done, end.skipped
                )),
                Ok(Some(Exported { done: 1, .. })) => w.say("1 message exported"),
                Ok(Some(end)) => w.say(&format!("{} messages exported", end.done)),
                Err(err) => w.say(&format!("Couldn't export {name}: {err}")),
            }
        });
    }

    async fn export_to_picked(
        self: &Rc<Self>,
        account: &str,
        folder: &str,
        name: &str,
    ) -> Result<Option<Exported>, String> {
        let dialog = gtk::FileDialog::builder()
            .title(format!("Export {name} to a Folder"))
            .modal(true)
            .build();
        let picked = dialog.select_folder_future(Some(&self.window)).await.ok();
        let Some(picked) = picked.and_then(|folder| folder.path()) else {
            return Ok(None);
        };
        let params = json!({ "account": account, "folder": folder, "all": true });
        let listed = self.core.call("messages.exportUids", params).await?;
        let uids: Vec<u64> = listed["uids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .collect();
        if uids.is_empty() {
            return Err("there are no messages in it".to_string());
        }
        let into = folder_for(&picked, name)?;
        let passing = self.passing_folder()?;

        let canceled = Rc::new(Cell::new(false));
        let toast = adw::Toast::builder()
            .title(progress(0, uids.len()))
            .button_label("Cancel")
            .timeout(0)
            .build();
        let stop = canceled.clone();
        toast.connect_button_clicked(move |_| stop.set(true));
        // Put away, it goes on; only the button stops it.
        self.toasts.add_toast(toast.clone());

        let mut end = Exported {
            done: 0,
            skipped: 0,
            canceled: false,
        };
        let (mut failures, mut why) = (0, None);
        for batch in uids.chunks(BATCH) {
            if canceled.get() {
                end.canceled = true;
                break;
            }
            if failures >= FAILURES {
                end.skipped += batch.len();
                continue;
            }
            let params = json!({
                "account": account,
                "folder": folder,
                "uids": batch,
                "dir": passing,
            });
            let (written, stopped) = match self.core.call("messages.saveRawBatch", params).await {
                Ok(saved) => {
                    failures = 0;
                    let saved: Vec<u64> = saved["saved"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64)
                        .collect();
                    let (from, to) = (passing.clone(), into.clone());
                    gio::spawn_blocking(move || put(&from, &saved, &to))
                        .await
                        .unwrap_or_else(|_| (0, Some("something went wrong".to_string())))
                }
                Err(err) => {
                    failures += 1;
                    why = Some(err);
                    (0, None)
                }
            };
            end.done += written;
            if let Some(err) = stopped {
                // Nowhere to write to: the rest would go the same way.
                why = Some(err);
                end.skipped = uids.len() - end.done;
                break;
            }
            end.skipped += batch.len() - written;
            toast.set_title(&progress(end.done + end.skipped, uids.len()));
        }
        toast.dismiss();
        let _ = std::fs::remove_dir_all(&passing);
        if end.done == 0 {
            // Only if it is empty.
            let _ = std::fs::remove_dir(&into);
            if !end.canceled {
                return Err(why.unwrap_or_else(|| "none could be read".to_string()));
            }
        }
        Ok(Some(end))
    }
}

fn progress(done: usize, total: usize) -> String {
    format!("Exporting {done} of {total} messages…")
}

/// A new folder in `picked` for the messages of the one called `name`.
fn folder_for(picked: &Path, name: &str) -> Result<PathBuf, String> {
    let name = ask::file_name(name, "");
    let name = name.trim_end_matches('.');
    let free = std::iter::once(picked.join(name))
        .chain((2..1000).map(|n| picked.join(format!("{name} ({n})"))))
        .find(|path| !path.exists())
        .ok_or("too many folders there have this name")?;
    std::fs::create_dir(&free).map_err(|err| err.to_string())?;
    Ok(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_by_day_and_subject() {
        let raw = b"From: maya@example.org\r\nSubject: Garden\r\n plan: a/b\r\n\
            Date: Thu, 17 Dec 2026 09:30:00 +0100\r\n\r\nSubject: not this\r\n";
        assert_eq!(name_of(raw), "2026-12-17 Garden plan a b.eml");
        assert_eq!(name_of(b"\r\nSubject: not this\r\n"), "message.eml");
        assert_eq!(name_of(b"SUBJECT:\r\nDate: soon\r\n\r\n"), "message.eml");
    }

    #[test]
    fn encoded_words_are_read() {
        assert_eq!(decoded("=?utf-8?q?Caf=C3=A9_menu?="), "Café menu");
        assert_eq!(decoded("=?UTF-8?B?w6k=?= =?utf-8?b?w6k=?= x"), "éé x");
        assert_eq!(decoded("Re: =?iso-8859-1*en?Q?=E9t=E9?="), "Re: été");
        // What isn't one stays as it is.
        assert_eq!(decoded("a =? b"), "a =? b");
        assert_eq!(decoded("=?utf-8?x?a?="), "=?utf-8?x?a?=");
        for broken in ["=?utf-8\0?q?a?=", "=?utf-8?b?w6\0k=?="] {
            assert_eq!(decoded(broken), broken);
        }
        assert_eq!(decoded("=?utf-8?q?=C?="), "=?utf-8?q?=C?=");
    }
}
