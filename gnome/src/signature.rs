//! Signatures: an account's own, or the app-wide one it follows. Meron keeps
//! them as HTML. A message is signed with their text, made the same way as in
//! Meron's other apps, and what formatting the editor has is put on it.

use super::str_of;
use crate::compose::FORWARDED_MESSAGE_MARKER;
use serde_json::Value;

/// A signature's text: a block ends a line, `<br>` breaks one, and the rest
/// of the markup goes.
pub fn to_text(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            rest = &rest[open..];
            break;
        };
        let tag = rest[open + 1..open + close].trim().to_lowercase();
        let (closing, name) = match tag.strip_prefix('/') {
            Some(name) => (true, name),
            None => (false, tag.as_str()),
        };
        let name = name
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or_default();
        let ends_line = match name {
            "br" | "hr" => !closing,
            "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote"
            | "pre" => closing,
            _ => false,
        };
        if ends_line {
            text.push('\n');
        }
        rest = &rest[open + close + 1..];
    }
    text.push_str(rest);
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let lines: Vec<&str> = text.split('\n').map(str::trim).collect();
    lines.join("\n").trim().to_string()
}

/// Text as a signature is stored: a paragraph, its lines broken.
pub fn to_html(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<p>{}</p>", escaped.replace('\n', "<br>"))
}

/// The HTML of an account's own signature, whether or not it uses it: the
/// default of those it has.
pub fn own_html(account: &Value) -> String {
    let own = &account["signature"];
    let default = own["defaultId"].as_str();
    own["signatures"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|named| default.is_some() && named["id"].as_str() == default)
        .map(|named| str_of(named, "html"))
        .unwrap_or_else(|| str_of(own, "html"))
}

/// The HTML a message from `account` is signed with: its own signature,
/// none, or the app-wide one.
pub fn html_for(account: &Value, app_wide: &str) -> String {
    match account["signature"]["mode"].as_str() {
        Some("none") => String::new(),
        Some("custom") => own_html(account),
        _ => app_wide.to_string(),
    }
}

/// The text of it.
pub fn text_for(account: &Value, app_wide: &str) -> String {
    to_text(&html_for(account, app_wide))
}

/// A message's text signed: below what is written, and above a forwarded
/// message, with room for the cursor.
pub fn sign(body: &str, signature: &str) -> String {
    if signature.is_empty() {
        return body.to_string();
    }
    let (written, forwarded) =
        body.split_at(body.find(FORWARDED_MESSAGE_MARKER).unwrap_or(body.len()));
    let written = match written.trim_end_matches('\n') {
        blank if blank.trim().is_empty() => "",
        written => written,
    };
    if forwarded.is_empty() {
        format!("{written}\n\n{signature}")
    } else {
        format!("{written}\n\n{signature}\n\n{forwarded}")
    }
}

/// A quick reply signed as it goes out.
pub fn sign_reply(body: &str, signature: &str) -> String {
    if signature.is_empty() {
        body.to_string()
    } else if body.trim().is_empty() {
        signature.to_string()
    } else {
        format!("{body}\n\n{signature}")
    }
}

/// Where `signature` is in the text, with the blank line before it.
pub fn place(body: &str, signature: &str) -> Option<usize> {
    let block = format!("\n\n{signature}");
    body.match_indices(&block)
        .map(|(at, _)| at)
        .find(|at| matches!(body[at + block.len()..].chars().next(), None | Some('\n')))
}

/// The text with the signature `old`, where this app put it, changed for
/// `new`, as the message goes to another account. None when it isn't there
/// as it was: what was edited is the user's. An unsigned text is signed.
pub fn swap(body: &str, old: &str, new: &str) -> Option<String> {
    if old.is_empty() {
        return Some(sign(body, new));
    }
    let at = place(body, old)?;
    let block = format!("\n\n{old}");
    let signed = if new.is_empty() {
        String::new()
    } else {
        format!("\n\n{new}")
    };
    Some(format!(
        "{}{signed}{}",
        &body[..at],
        &body[at + block.len()..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_keeps_lines_and_drops_markup() {
        assert_eq!(
            to_text("<p>Ann &amp; Co<br>Sales</p><p><a href=\"https://x\">x</a></p>"),
            "Ann & Co\nSales\nx"
        );
        assert_eq!(to_text(""), "");
        assert_eq!(to_text("a < b"), "a < b");
    }

    #[test]
    fn typed_text_comes_back() {
        for text in ["Ann\nSales & <Support>", "One", ""] {
            assert_eq!(to_text(&to_html(text)), text);
        }
    }

    #[test]
    fn an_account_follows_the_app_unless_it_has_its_own() {
        let app = "<p>App</p>";
        assert_eq!(text_for(&json!({}), app), "App");
        let account = |mode: &str| json!({ "signature": { "mode": mode, "html": "<p>Own</p>" } });
        assert_eq!(text_for(&account("global"), app), "App");
        assert_eq!(text_for(&account("custom"), app), "Own");
        assert_eq!(text_for(&account("none"), app), "");
        let several = json!({ "signature": {
            "mode": "custom", "html": "", "defaultId": "b",
            "signatures": [{ "id": "a", "html": "A" }, { "id": "b", "html": "B" }],
        }});
        assert_eq!(text_for(&several, app), "B");
    }

    #[test]
    fn signs_below_the_text_and_above_a_forward() {
        assert_eq!(sign("", "Ann"), "\n\nAnn");
        assert_eq!(sign("Hi\n", "Ann"), "Hi\n\nAnn");
        let marker = FORWARDED_MESSAGE_MARKER;
        assert_eq!(
            sign(&format!("\n\n{marker}\nOld"), "Ann"),
            format!("\n\nAnn\n\n{marker}\nOld")
        );
        // Below what was written above it already.
        assert_eq!(
            sign(&format!("FYI\n\n{marker}\nOld"), "Ann"),
            format!("FYI\n\nAnn\n\n{marker}\nOld")
        );
        assert_eq!(sign("Hi", ""), "Hi");
        assert_eq!(sign_reply("Hi", "Ann"), "Hi\n\nAnn");
        assert_eq!(sign_reply("", "Ann"), "Ann");
    }

    #[test]
    fn another_accounts_signature_takes_the_place() {
        assert_eq!(
            swap("Hi\n\nAnn\n\n---", "Ann", "Bob").as_deref(),
            Some("Hi\n\nBob\n\n---")
        );
        assert_eq!(swap("Hi\n\nAnn", "Ann", "").as_deref(), Some("Hi"));
        // Edited, or only the start of a word: left alone.
        assert_eq!(swap("Hi\n\nAnna", "Ann", "Bob"), None);
        assert_eq!(swap("Hi", "Ann", "Bob"), None);
        // From an account that doesn't sign, to one that does.
        assert_eq!(swap("Hi", "", "Bob").as_deref(), Some("Hi\n\nBob"));
    }
}
