//! Remote content in formatted mail: images and the like that load from the
//! internet, telling the sender that the mail was read. The core writes into
//! each page whether they may (the account's setting, or a sender always
//! allowed); held back, a message says so and offers to load them, as in
//! Meron.

use super::{Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

/// What starts an address in the page that would load by itself.
const LOADS: [&str; 8] = [
    "src=\"http",
    "src='http",
    "srcset=\"http",
    "background=\"http",
    "poster=\"http",
    "url(http",
    "url('http",
    "url(&quot;http",
];

const POLICY: &str = "http-equiv=\"Content-Security-Policy\" content=\"";

/// Where the page's policy is: the core writes it first, before anything of
/// the mail's own.
fn policy(html: &str) -> Option<std::ops::Range<usize>> {
    let start = html.find(POLICY)? + POLICY.len();
    let end = start + html[start..].find('"')?;
    Some(start..end)
}

fn loads_media(directive: &str) -> bool {
    matches!(
        directive.split_whitespace().next(),
        Some("img-src" | "media-src")
    )
}

/// Whether the page has remote content that its policy holds back.
pub fn is_blocked(html: &str) -> bool {
    let Some(policy) = policy(html) else {
        return false;
    };
    let allowed = html[policy.clone()]
        .split(';')
        .any(|directive| loads_media(directive) && directive.contains(" https:"));
    let rest = html[policy.end..].to_ascii_lowercase();
    !allowed && (LOADS.iter().any(|start| rest.contains(start)) || rest.contains("url(\"http"))
}

/// The page with its remote images and media let through, and nothing else:
/// scripts stay out.
pub fn allowed(html: &str) -> String {
    let Some(at) = policy(html) else {
        return html.to_string();
    };
    let policy: Vec<String> = html[at.clone()]
        .split(';')
        .map(|directive| {
            if loads_media(directive) && !directive.contains(" https:") {
                format!("{directive} http: https:")
            } else {
                directive.to_string()
            }
        })
        .collect();
    format!(
        "{}{}{}",
        &html[..at.start],
        policy.join(";"),
        &html[at.end..]
    )
}

impl Window {
    /// Whether this message's remote content is shown, whatever its page says.
    pub fn shows_remote(&self, message: &Value) -> bool {
        self.revealed.borrow().contains(&str_of(message, "id"))
            || self.prefs.trusts(&str_of(message, "from_addr"))
    }

    /// The button of a message whose remote content is held back. `show`
    /// draws the page again with it.
    pub fn remote_button(
        self: &Rc<Self>,
        message: &Value,
        show: impl Fn() + 'static,
    ) -> gtk::MenuButton {
        let (id, sender) = (str_of(message, "id"), str_of(message, "from_addr"));
        // Used, the button has nothing more to offer.
        let used: Rc<RefCell<glib::WeakRef<gtk::MenuButton>>> = Rc::default();
        let show = {
            let used = used.clone();
            Rc::new(move || {
                show();
                if let Some(button) = used.borrow().upgrade() {
                    button.set_visible(false);
                }
            })
        };
        let reveal: Rc<dyn Fn()> = {
            let (w, show) = (Rc::downgrade(self), show.clone());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    w.revealed.borrow_mut().insert(id.clone());
                    show();
                }
            })
        };
        let trust: Rc<dyn Fn()> = {
            let (w, sender) = (Rc::downgrade(self), sender.clone());
            Rc::new(move || {
                let (w, sender, show) = (w.clone(), sender.clone(), show.clone());
                glib::spawn_future_local(async move {
                    if let Some(w) = w.upgrade()
                        && w.trust_sender(&sender, true).await
                    {
                        show();
                    }
                });
            })
        };
        let always = format!("Always Allow from {sender}");
        let mut items: Vec<ask::Choice> = vec![("Show Remote Content", reveal)];
        // One's own mail, and a sender without an address, is no one to trust.
        if !sender.is_empty() && message["outgoing"] != true {
            items.push((&always, trust));
        }
        let button = ask::menu("image-x-generic-symbolic", "Remote Content Blocked", items);
        button.add_css_class("message-menu");
        button.add_css_class("accent");
        used.replace(button.downgrade());
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(images: &str, body: &str) -> String {
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">\
             <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
             script-src 'none'; img-src {images}; media-src {images} blob:; \
             font-src 'self' data:;\"></head><body>{body}</body></html>"
        )
    }

    const PIXEL: &str = "<img src=\"https://example.org/a.png\">";

    #[test]
    fn only_a_page_that_would_load_something_is_blocked() {
        assert!(is_blocked(&page("'self' data:", PIXEL)));
        assert!(is_blocked(&page(
            "'self' data:",
            "<p style=\"background:url(http://a.example/x)\">"
        )));
        assert!(!is_blocked(&page("'self' data: http: https:", PIXEL)));
        // A link loads nothing by itself.
        assert!(!is_blocked(&page(
            "'self' data:",
            "<a href=\"https://example.org\">x</a>"
        )));
        assert!(!is_blocked(PIXEL));
        assert!(is_blocked(&page("'self' data:", &PIXEL.to_uppercase())));
    }

    #[test]
    fn allowing_opens_images_and_media_alone() {
        let html = allowed(&page("'self' data:", PIXEL));
        assert!(!is_blocked(&html));
        assert!(html.contains("img-src 'self' data: http: https:;"));
        assert!(html.contains("script-src 'none';") && html.contains("default-src 'none';"));
        assert!(html.contains("font-src 'self' data:;"));
        assert_eq!(allowed(&html), html);
        // A policy quoted in the mail itself is not the page's.
        let quoting = page("'self' data:", &format!("{PIXEL} {POLICY}img-src x\""));
        assert!(allowed(&quoting).contains(&format!("{POLICY}img-src x\"")));
    }
}
