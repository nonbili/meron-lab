//! Files AI assistants attach to drafts, as in Meron. A tool call can't carry
//! a file, so `create_upload` gives a URL good for one: the client sends the
//! file's bytes there, and a draft then names the upload. The URL is the only
//! credential that takes, so the client's own need not reach a shell.

use super::str_of;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where the URLs start; the upload's id follows.
pub const PREFIX: &str = "/mcp/uploads/";
/// The largest file, and all of a client's that wait at once.
pub const LARGEST: i64 = 50 << 20;
const LARGEST_ALL: i64 = 64 << 20;
const MOST: usize = 32;
/// How long one that nothing uses is kept.
const KEPT: Duration = Duration::from_secs(60 * 60);

struct Upload {
    /// The hash of the credential it was asked for with: with that replaced,
    /// its uploads end too.
    client: String,
    name: String,
    /// Where the file is, once it came.
    path: Option<PathBuf>,
    /// How large it is, or the room held for one on its way.
    size: i64,
    idle_since: Instant,
    /// The file is on its way, or a draft is being saved with it.
    busy: bool,
}

impl Upload {
    fn rest(&mut self) {
        self.busy = false;
        self.idle_since = Instant::now();
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A status, and why.
pub type Refusal = (u32, String);

#[derive(Default)]
pub struct Uploads {
    by_id: RefCell<HashMap<String, Upload>>,
}

/// The name a file has in the message, without the folders it came from.
fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    match last {
        "" | "." | ".." => "attachment".to_string(),
        name => name.to_string(),
    }
}

impl Uploads {
    fn expire(&self) {
        self.by_id
            .borrow_mut()
            .retain(|_, one| one.busy || one.idle_since.elapsed() < KEPT);
    }

    /// Let go of every file.
    pub fn clear(&self) {
        self.by_id.borrow_mut().clear();
    }

    /// Room for one file of `client`: its id.
    pub fn create(&self, client: &str, name: &str) -> Result<String, String> {
        if name.trim().is_empty() || name.len() > 255 || name.contains(char::is_control) {
            return Err("filename must be 1–255 bytes, without line breaks".into());
        }
        self.expire();
        let mut all = self.by_id.borrow_mut();
        if all.values().filter(|one| one.client == client).count() >= MOST {
            return Err(
                "Too many uploads are waiting; use them in a draft first, or wait for them to \
                 expire"
                    .into(),
            );
        }
        let id = glib::uuid_string_random().to_string();
        all.insert(
            id.clone(),
            Upload {
                client: client.to_string(),
                name: safe_name(name),
                path: None,
                size: 0,
                idle_since: Instant::now(),
                busy: false,
            },
        );
        Ok(id)
    }

    /// Whose upload it is, while it can be used.
    pub fn client_of(&self, id: &str) -> Option<String> {
        self.expire();
        self.by_id.borrow().get(id).map(|one| one.client.clone())
    }

    /// Hold room for a file of `length` bytes about to come.
    pub fn begin(&self, id: &str, length: i64) -> Result<(), Refusal> {
        let mut all = self.by_id.borrow_mut();
        let Some(upload) = all.get(id) else {
            return Err((404, "Unknown or expired upload URL".into()));
        };
        if upload.busy || upload.path.is_some() {
            let said = "This upload URL was already used; get another with create_upload";
            return Err((409, said.into()));
        }
        let held: i64 = all
            .values()
            .filter(|one| one.client == upload.client)
            .map(|one| one.size)
            .sum();
        if length > LARGEST || held + length > LARGEST_ALL {
            let said = format!(
                "The file is too large: at most {} MB each, and {} MB for all files waiting to \
                 be attached",
                LARGEST >> 20,
                LARGEST_ALL >> 20
            );
            return Err((413, said));
        }
        if let Some(upload) = all.get_mut(id) {
            upload.busy = true;
            upload.size = length;
        }
        Ok(())
    }

    /// The file didn't come whole: its URL is good for another try.
    pub fn give_up(&self, id: &str) {
        if let Some(upload) = self.by_id.borrow_mut().get_mut(id)
            && upload.busy
            && upload.path.is_none()
        {
            upload.size = 0;
            upload.rest();
        }
    }

    /// The file came, and is at `path`.
    pub fn came(&self, id: &str, path: PathBuf) -> Result<(), Refusal> {
        match self.by_id.borrow_mut().get_mut(id) {
            Some(upload) if upload.busy && upload.path.is_none() => {
                upload.path = Some(path);
                upload.rest();
                Ok(())
            }
            // Cleared or given up meanwhile.
            _ => {
                let _ = std::fs::remove_file(&path);
                Err((404, "Unknown or expired upload URL".into()))
            }
        }
    }

    /// The files of `client`'s uploads `ids` as the core takes attachments,
    /// held until `release`.
    pub fn take(&self, client: &str, ids: &[String]) -> Result<Vec<Value>, String> {
        self.expire();
        let mut taken = Vec::new();
        for (at, id) in ids.iter().enumerate() {
            match self.take_one(client, id) {
                Ok(file) => taken.push(file),
                Err(err) => {
                    self.release(&ids[..at], false);
                    return Err(err);
                }
            }
        }
        Ok(taken)
    }

    fn take_one(&self, client: &str, id: &str) -> Result<Value, String> {
        let mut all = self.by_id.borrow_mut();
        let upload = all
            .get_mut(id)
            .filter(|one| one.client == client)
            .ok_or_else(|| {
                format!("Unknown, used or expired upload {id}; get another with create_upload")
            })?;
        if upload.busy {
            return Err(format!(
                "Upload {id} is still arriving, in use, or listed twice"
            ));
        }
        let Some(path) = &upload.path else {
            return Err(format!("No file was sent to the upload_url of {id} yet"));
        };
        let kind = gio::content_type_guess(Some(Path::new(&upload.name)), None::<&[u8]>).0;
        let kind = gio::content_type_get_mime_type(&kind);
        let kind = kind.map_or_else(
            || "application/octet-stream".into(),
            |kind| kind.to_string(),
        );
        let file = json!({ "filename": upload.name, "mime": kind, "path": path });
        upload.busy = true;
        Ok(file)
    }

    /// A draft with these was `saved`, which uses them up, or wasn't.
    pub fn release(&self, ids: &[String], saved: bool) {
        let mut all = self.by_id.borrow_mut();
        for id in ids {
            if saved {
                all.remove(id);
            } else if let Some(upload) = all.get_mut(id) {
                upload.rest();
            }
        }
    }
}

/// Keep `data` in a file of its own for this user only.
pub fn keep(data: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let name = format!("meron-upload-{}", glib::uuid_string_random());
    let path = std::env::temp_dir().join(name);
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    if let Err(err) = file.write_all(data) {
        let _ = std::fs::remove_file(&path);
        return Err(err);
    }
    Ok(path)
}

/// The uploads a draft names.
pub fn named(args: &Value) -> Result<Vec<String>, String> {
    let wrong = "attachments must be a list of upload_id values from create_upload";
    match &args["attachments"] {
        Value::Null => Ok(Vec::new()),
        Value::Array(ids) => ids
            .iter()
            .map(|id| id.as_str().map(str::to_string).ok_or(wrong.to_string()))
            .collect(),
        _ => Err(wrong.into()),
    }
}

/// The addresses an account may send from, its own first.
pub fn send_as(account: &Value) -> Vec<Value> {
    let own = json!({ "email": account["email"], "name": account["sender_name"] });
    let aliases = account["aliases"].as_array().into_iter().flatten();
    std::iter::once(own)
        .chain(aliases.map(|alias| json!({ "email": alias["email"], "name": alias["name"] })))
        .collect()
}

/// The one of an account's addresses that `from` names, as it is saved.
pub fn sender(account: &Value, from: &str) -> Option<String> {
    send_as(account)
        .iter()
        .map(|address| str_of(address, "email").trim().to_string())
        .find(|email| !email.is_empty() && email.eq_ignore_ascii_case(from.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(uploads: &Uploads, client: &str, data: &[u8]) -> (String, PathBuf) {
        let id = uploads.create(client, "../notes/report.pdf").unwrap();
        uploads.begin(&id, data.len() as i64).unwrap();
        let path = keep(data).unwrap();
        uploads.came(&id, path.clone()).unwrap();
        (id, path)
    }

    #[test]
    fn a_file_is_attached_once() {
        let uploads = Uploads::default();
        let (id, path) = sent(&uploads, "c", b"%PDF");
        assert!(uploads.begin(&id, 1).is_err());
        assert!(uploads.take("other", std::slice::from_ref(&id)).is_err());
        let files = uploads.take("c", std::slice::from_ref(&id)).unwrap();
        assert_eq!(files[0]["filename"], "report.pdf");
        assert_eq!(files[0]["mime"], "application/pdf");
        // Not saved: it can be used again.
        uploads.release(std::slice::from_ref(&id), false);
        uploads.take("c", std::slice::from_ref(&id)).unwrap();
        uploads.release(std::slice::from_ref(&id), true);
        assert!(!path.exists());
        assert!(uploads.take("c", &[id]).is_err());
    }

    #[test]
    fn one_that_cant_be_taken_holds_none() {
        let uploads = Uploads::default();
        let (id, path) = sent(&uploads, "c", b"x");
        assert!(uploads.take("c", &[id.clone(), "gone".into()]).is_err());
        // Listed twice.
        assert!(uploads.take("c", &[id.clone(), id.clone()]).is_err());
        assert!(uploads.take("c", &[id]).is_ok());
        uploads.clear();
        assert!(!path.exists());
    }

    #[test]
    fn a_file_has_to_fit() {
        let uploads = Uploads::default();
        let first = uploads.create("c", "a").unwrap();
        assert_eq!(uploads.begin(&first, LARGEST + 1).unwrap_err().0, 413);
        uploads.begin(&first, LARGEST).unwrap();
        let second = uploads.create("c", "b").unwrap();
        assert_eq!(uploads.begin(&second, 20 << 20).unwrap_err().0, 413);
        // Another client has room of its own.
        let theirs = uploads.create("d", "b").unwrap();
        assert!(uploads.begin(&theirs, 20 << 20).is_ok());
        // One that broke off makes room, and may be tried again.
        uploads.give_up(&first);
        assert!(uploads.begin(&second, 20 << 20).is_ok());
        assert!(uploads.begin(&first, 1).is_ok());
        assert_eq!(uploads.begin("gone", 1).unwrap_err().0, 404);
        assert!(uploads.create("c", "a\nb").is_err());
    }

    #[test]
    fn mail_goes_from_an_address_of_the_account() {
        let account = json!({
            "email": "Ann@example.org", "sender_name": "Ann",
            "aliases": [{ "email": "shop@example.org", "name": "Shop" }],
        });
        assert_eq!(send_as(&account).len(), 2);
        assert_eq!(
            sender(&account, " ann@EXAMPLE.org "),
            Some("Ann@example.org".into())
        );
        assert_eq!(sender(&account, "bob@example.org"), None);
        assert_eq!(sender(&json!({}), ""), None);
    }
}
