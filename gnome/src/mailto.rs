//! What the app is given to open: an .eml file, or a mailto: address, from
//! the command line or another app.

use super::Window;
use super::compose::Draft;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;
use std::time::Duration;

/// How long a message waits for the accounts it could go out from.
const PATIENCE: u32 = 300;

/// The message a mailto: address asks for (RFC 6068). It can fill in the
/// recipients, the subject and the text, but never attach a file.
fn draft_from(uri: &str) -> Option<Draft> {
    let rest = uri
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
        // GIO may hand it on as mailto:///bob@example.org.
        .map(|_| uri[7..].trim_start_matches('/'))?;
    let decoded = |text: &str| {
        glib::Uri::unescape_string(text, None::<&str>)
            .map(|text| text.to_string())
            .unwrap_or_else(|| text.to_string())
    };
    // One line, as headers are.
    let line = |text: &str| decoded(text).replace(['\r', '\n'], " ").trim().to_string();
    let (to, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let mut draft = Draft::to(&line(to));
    let join = |list: &mut String, more: String| {
        if !list.is_empty() && !more.is_empty() {
            list.push_str(", ");
        }
        list.push_str(&more);
    };
    let fields = fields.split('#').next().unwrap_or_default();
    for (name, value) in fields.split('&').filter_map(|field| field.split_once('=')) {
        match name.to_ascii_lowercase().as_str() {
            "to" => join(&mut draft.to, line(value)),
            "cc" => join(&mut draft.cc, line(value)),
            "bcc" => join(&mut draft.bcc, line(value)),
            "subject" => draft.subject = line(value),
            "body" => draft.body = decoded(value).replace("\r\n", "\n"),
            _ => {}
        }
    }
    Some(draft)
}

impl Window {
    // feature: compose.mailto
    pub fn open_given(self: &Rc<Self>, file: &gio::File) {
        if let Some(draft) = draft_from(&file.uri()) {
            let w = self.clone();
            glib::spawn_future_local(async move {
                for _ in 0..PATIENCE {
                    if !w.accounts.borrow().is_empty() {
                        break;
                    }
                    glib::timeout_future(Duration::from_millis(100)).await;
                }
                w.compose(draft);
            });
            return;
        }
        match file.path() {
            Some(path) => self.open_eml(path),
            None => self.say("Only files on this computer can be opened"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_fills_in_a_message() {
        let draft = draft_from(
            "mailto:bob@example.org?subject=Lunch%20plans&cc=carol@example.org&body=Hi%0D%0AThere&attach=/etc/passwd",
        )
        .unwrap();
        assert_eq!(draft.to, "bob@example.org");
        assert_eq!(draft.cc, "carol@example.org");
        assert_eq!(draft.subject, "Lunch plans");
        assert_eq!(draft.body, "Hi\nThere");
        assert!(draft.attachments.is_empty());
    }

    #[test]
    fn recipients_add_up_and_stay_on_one_line() {
        let draft = draft_from("MAILTO:a@x.org?to=b@x.org&subject=1%0A2").unwrap();
        assert_eq!(draft.to, "a@x.org, b@x.org");
        assert_eq!(draft.subject, "1 2");
        assert_eq!(draft_from("mailto:").unwrap().to, "");
        let given = draft_from("mailto:///bob@example.org?subject=x").unwrap();
        assert_eq!(
            (given.to.as_str(), given.subject.as_str()),
            ("bob@example.org", "x")
        );
        assert!(draft_from("file:///a.eml").is_none());
    }
}
