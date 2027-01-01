//! What changed in Meron's releases, looked up when asked for, as in Meron.

use super::i18n::t;
use super::{Window, label, scrolled, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// A release's day, as written here.
fn day(date: &str) -> String {
    glib::DateTime::from_iso8601(date, None)
        .and_then(|date| date.to_local())
        .map(|day| super::region::day_in_numbers(&day))
        .unwrap_or_default()
}

fn release_group(release: &Value) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(glib::markup_escape_text(&str_of(release, "version")))
        .build();
    group.set_header_suffix(Some(&label(
        &day(&str_of(release, "date")),
        &["dim-label", "caption"],
    )));
    let notes = release["notes"].as_array().into_iter().flatten();
    let notes: Vec<String> = notes
        .filter_map(Value::as_str)
        .map(|note| format!("• {note}"))
        .collect();
    let text = if notes.is_empty() {
        t("changelog.empty").to_string()
    } else {
        notes.join("\n")
    };
    let text = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .selectable(true)
        .build();
    group.add(&text);
    group
}

impl Window {
    // feature: app.changelog
    pub fn whats_new(self: &Rc<Self>) {
        let stack = gtk::Stack::new();
        let waiting = adw::Spinner::builder()
            .width_request(32)
            .height_request(32)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        stack.add_child(&waiting);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&stack));
        let dialog = adw::Dialog::builder()
            .title(t("changelog.title"))
            .content_width(520)
            .content_height(600)
            .child(&view)
            .build();
        dialog.present(Some(&self.window));
        self.load_releases(&stack);
    }

    fn load_releases(self: &Rc<Self>, stack: &gtk::Stack) {
        let (w, stack) = (self.clone(), stack.downgrade());
        glib::spawn_future_local(async move {
            let params = json!({ "variant": "desktop" });
            let found = w.core.call("changelog.fetch", params).await;
            let Some(stack) = stack.upgrade() else { return };
            let failed = |title: &str, why: &str| {
                adw::StatusPage::builder()
                    .icon_name("network-error-symbolic")
                    .title(title)
                    .description(glib::markup_escape_text(why))
                    .build()
            };
            let content: gtk::Widget = match found {
                Ok(answer) => {
                    let releases = answer["releases"].as_array().cloned().unwrap_or_default();
                    if releases.is_empty() {
                        failed(t("changelog.empty"), "").upcast()
                    } else {
                        let list = gtk::Box::builder()
                            .orientation(gtk::Orientation::Vertical)
                            .spacing(24)
                            .margin_top(12)
                            .margin_bottom(24)
                            .margin_start(18)
                            .margin_end(18)
                            .build();
                        for release in &releases {
                            list.append(&release_group(release));
                        }
                        scrolled(&list).upcast()
                    }
                }
                Err(err) => {
                    let page = failed(t("changelog.error"), &err);
                    let again = gtk::Button::builder()
                        .label(t("updates.retry"))
                        .css_classes(["pill"])
                        .halign(gtk::Align::Center)
                        .build();
                    let (w, stack) = (Rc::downgrade(&w), stack.downgrade());
                    again.connect_clicked(move |_| {
                        if let (Some(w), Some(stack)) = (w.upgrade(), stack.upgrade()) {
                            if let Some(waiting) = stack.first_child() {
                                stack.set_visible_child(&waiting);
                            }
                            w.load_releases(&stack);
                        }
                    });
                    page.set_child(Some(&again));
                    page.upcast()
                }
            };
            stack.add_child(&content);
            stack.set_visible_child(&content);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_date_is_left_out() {
        assert_eq!(day("soon"), "");
        assert!(!day("2026-05-01T10:00:00+00:00").is_empty());
    }
}
