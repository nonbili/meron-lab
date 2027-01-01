//! The search field of the mail view and the board, as in Meron: centered in
//! the header bar, with Meron's search options behind an icon at its right
//! end. The options build the same search terms Meron does (from:, is:unread,
//! after:…), through the core, so the text in the field stays the one truth.

use super::Window;
use super::i18n::t;
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

pub struct SearchField {
    /// The field with the options icon over its right end.
    pub root: gtk::Overlay,
    pub entry: gtk::SearchEntry,
    pub options: Options,
}

impl SearchField {
    /// Clicking anywhere else in `window` leaves the field, also where nothing
    /// takes the focus from it.
    fn leave_on_click_outside(&self, window: &impl IsA<gtk::Widget>) {
        let click = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let (field, entry) = (self.root.downgrade(), self.entry.downgrade());
        click.connect_pressed(move |click, _, x, y| {
            let (Some(field), Some(entry), Some(window)) =
                (field.upgrade(), entry.upgrade(), click.widget())
            else {
                return;
            };
            let Some(root) = window.root() else { return };
            let within =
                |widget: &gtk::Widget, of: &gtk::Widget| widget == of || widget.is_ancestor(of);
            let typing = root
                .focus()
                .is_some_and(|at| within(&at, entry.upcast_ref()));
            let inside = window
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|at| within(&at, field.upcast_ref()));
            if typing && !inside {
                root.set_focus(None::<&gtk::Widget>);
            }
        });
        window.add_controller(click);
    }
}

/// What a search is limited to, inside the field before what is typed, with a
/// button to search everything again.
pub struct Chip {
    root: gtk::Box,
    label: gtk::Label,
    close: gtk::Button,
}

impl Chip {
    /// A chip in `entry`, hidden until it has something to show. `everything`
    /// says what its button goes back to searching.
    pub fn new(entry: &gtk::SearchEntry, everything: &str) -> Chip {
        let label = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(18)
            .build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(everything)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        // The entry claims every press inside it, which would cancel the
        // button's own click, so the press is claimed here first.
        let click = gtk::GestureClick::new();
        click.connect_pressed(|click, _, _, _| {
            click.set_state(gtk::EventSequenceState::Claimed);
        });
        click.connect_released(|click, _, x, y| {
            let button = click.widget().and_downcast::<gtk::Button>();
            if let Some(button) = button.filter(|button| button.contains(x, y)) {
                button.emit_clicked();
            }
        });
        close.add_controller(click);
        let root = gtk::Box::builder()
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["search-chip"])
            .visible(false)
            .build();
        root.append(&label);
        root.append(&close);
        // By itself the entry gives room only to the children it made, and lets
        // go only of them.
        entry.set_layout_manager(Some(gtk::BoxLayout::new(gtk::Orientation::Horizontal)));
        if let Some(text) = entry.delegate().and_downcast::<gtk::Text>() {
            text.set_hexpand(true);
        }
        // After the magnifier.
        root.insert_after(entry, entry.first_child().as_ref());
        let chip = root.downgrade();
        entry.connect_destroy(move |_| {
            if let Some(chip) = chip.upgrade() {
                chip.unparent();
            }
        });
        Chip { root, label, close }
    }

    /// Show `name` after a small copy of `avatar`, with `place` as the tooltip.
    pub fn show(&self, avatar: &adw::Avatar, name: &str, place: &str) {
        self.drop_avatar();
        let small = adw::Avatar::new(16, None, true);
        // Its picture may still be on its way. Its color is a class.
        for property in [
            "text",
            "show-initials",
            "icon-name",
            "custom-image",
            "css-classes",
        ] {
            avatar
                .bind_property(property, &small, property)
                .sync_create()
                .build();
        }
        self.root.prepend(&small);
        self.label.set_label(name);
        self.label.set_tooltip_text(Some(place));
        // The avatar's text is only initials.
        self.label
            .update_property(&[gtk::accessible::Property::Label(place)]);
        self.root.set_visible(true);
    }

    pub fn hide(&self) {
        self.root.set_visible(false);
        self.drop_avatar();
    }

    fn drop_avatar(&self) {
        if let Some(old) = self.root.first_child().filter(|old| *old != self.label) {
            self.root.remove(&old);
        }
    }

    /// Call `remove` for its button, and for Backspace with nothing typed.
    pub fn connect_remove(&self, entry: &gtk::SearchEntry, remove: impl Fn() + 'static) {
        let remove = Rc::new(remove);
        let removing = remove.clone();
        self.close.connect_clicked(move |_| removing());
        // Not from the key itself, which an input method may be using.
        if let Some(text) = entry.delegate().and_downcast::<gtk::Text>() {
            let chip = self.root.downgrade();
            text.connect_backspace(move |text| {
                let shown = chip.upgrade().is_some_and(|chip| chip.is_visible());
                if shown && text.text().is_empty() {
                    // GTK would beep, with nothing to delete.
                    text.stop_signal_emission_by_name("backspace");
                    remove();
                }
            });
        }
    }
}

/// The options form, filled from the field's text when it opens.
#[derive(Clone)]
pub struct Options {
    pub button: gtk::MenuButton,
    from: adw::EntryRow,
    to: adw::EntryRow,
    subject: adw::EntryRow,
    tags: adw::EntryRow,
    words: adw::EntryRow,
    after: DateRow,
    before: DateRow,
    unread: gtk::CheckButton,
    starred: gtk::CheckButton,
    attachment: gtk::CheckButton,
    /// Where the view puts its own "Search in" choice.
    pub scope: gtk::Box,
    /// "Save Search as Column", on the board only.
    pub save: gtk::Button,
    pub search: gtk::Button,
}

/// The search field. Escape clears it, or, when it is already empty, leaves
/// it, so typing goes back to the rest of the window.
pub fn search_field(placeholder: &str) -> SearchField {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text(placeholder)
        .hexpand(true)
        .build();
    entry.add_css_class("with-options");
    entry.connect_stop_search(|entry| {
        if !entry.text().is_empty() {
            entry.set_text("");
        } else if let Some(root) = entry.root() {
            root.set_focus(None::<&gtk::Widget>);
        }
    });
    let options = options_form();
    let root = gtk::Overlay::builder().child(&entry).build();
    root.add_overlay(&options.button);
    SearchField {
        root,
        entry,
        options,
    }
}

fn options_form() -> Options {
    let row = |title: &str| adw::EntryRow::builder().title(title).build();
    let (from, to, subject, tags, words) = (
        row(t("composer.fields.from")),
        row(t("composer.fields.to")),
        row(t("composer.fields.subject")),
        row(t("tags.title")),
        row(t("search.hasWords")),
    );
    let (after, before) = (
        DateRow::new(t("search.after")),
        DateRow::new(t("search.before")),
    );
    let fields = gtk::ListBox::new();
    fields.add_css_class("boxed-list");
    fields.set_selection_mode(gtk::SelectionMode::None);
    for widget in [&from, &to, &subject, &tags, &words] {
        fields.append(widget);
    }
    fields.append(&after.row);
    fields.append(&before.row);

    let check = |label: &str| gtk::CheckButton::with_label(label);
    let (unread, starred, attachment) = (
        check(t("filters.unread")),
        check(t("filters.starred")),
        check(t("filters.hasAttachment")),
    );
    let checks = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    checks.append(&unread);
    checks.append(&starred);
    checks.append(&attachment);

    let scope = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let save = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("list-add-symbolic")
                .label(t("kanban.actions.saveSearchAsColumn"))
                .build(),
        )
        .visible(false)
        .build();
    save.add_css_class("flat");
    let search = gtk::Button::with_label(t("kanban.actions.search"));
    search.add_css_class("suggested-action");
    let spacer = gtk::Box::builder().hexpand(true).build();
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.append(&save);
    actions.append(&spacer);
    actions.append(&search);

    let form = gtk::Box::new(gtk::Orientation::Vertical, 12);
    form.add_css_class("search-options");
    form.append(&scope);
    form.append(&fields);
    form.append(&checks);
    form.append(&actions);
    let popover = gtk::Popover::builder().child(&form).build();
    let button = gtk::MenuButton::builder()
        .icon_name("meron-search-options-symbolic")
        .tooltip_text(t("search.options"))
        .popover(&popover)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.add_css_class("search-options-button");
    Options {
        button,
        from,
        to,
        subject,
        tags,
        words,
        after,
        before,
        unread,
        starred,
        attachment,
        scope,
        save,
        search,
    }
}

impl Options {
    fn fill(&self, fields: &Value) {
        let text = |key: &str| fields[key].as_str().unwrap_or_default().to_string();
        self.from.set_text(&text("from"));
        self.to.set_text(&text("to"));
        self.subject.set_text(&text("subject"));
        self.tags.set_text(&text("tags"));
        self.words.set_text(&text("words"));
        self.after.set(&text("after"));
        self.before.set(&text("before"));
        let flag = |key: &str| fields[key].as_bool().unwrap_or(false);
        self.unread.set_active(flag("unread"));
        self.starred.set_active(flag("starred"));
        self.attachment.set_active(flag("has_attachment"));
    }

    fn fields(&self) -> Value {
        json!({
            "from": self.from.text().as_str(),
            "to": self.to.text().as_str(),
            "subject": self.subject.text().as_str(),
            "tags": self.tags.text().as_str(),
            "words": self.words.text().as_str(),
            "after": self.after.value.borrow().clone(),
            "before": self.before.value.borrow().clone(),
            "unread": self.unread.is_active(),
            "starred": self.starred.is_active(),
            "has_attachment": self.attachment.is_active(),
        })
    }
}

/// A date for "After" or "Before", picked from a calendar; empty means any.
#[derive(Clone)]
struct DateRow {
    row: adw::ActionRow,
    label: gtk::Label,
    value: Rc<RefCell<String>>,
}

impl DateRow {
    fn new(title: &str) -> Self {
        let label = gtk::Label::new(Some(t("search.anyDate")));
        let calendar = gtk::Calendar::new();
        let clear = gtk::Button::with_label(t("search.anyDate"));
        clear.add_css_class("flat");
        let picker = gtk::Box::new(gtk::Orientation::Vertical, 6);
        picker.append(&calendar);
        picker.append(&clear);
        let popover = gtk::Popover::builder().child(&picker).build();
        let button = gtk::MenuButton::builder()
            .child(&label)
            .popover(&popover)
            .valign(gtk::Align::Center)
            .build();
        button.add_css_class("flat");
        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(&button);
        row.set_activatable_widget(Some(&button));
        let this = DateRow {
            row,
            label,
            value: Rc::default(),
        };
        let (value, shown, menu) = (this.value.clone(), this.label.clone(), popover.clone());
        calendar.connect_day_selected(move |calendar| {
            let date = calendar
                .date()
                .format("%Y-%m-%d")
                .map(|d| d.to_string())
                .unwrap_or_default();
            shown.set_label(&date);
            *value.borrow_mut() = date;
            menu.popdown();
        });
        let (value, shown) = (this.value.clone(), this.label.clone());
        clear.connect_clicked(move |_| {
            shown.set_label(t("search.anyDate"));
            value.borrow_mut().clear();
            popover.popdown();
        });
        this
    }

    fn set(&self, date: &str) {
        *self.value.borrow_mut() = date.to_string();
        self.label.set_label(if date.is_empty() {
            t("search.anyDate")
        } else {
            date
        });
    }
}

impl Window {
    /// Fill the options from the field when they open, and on "Search" put
    /// what they describe back into the field, which runs the search.
    pub(super) fn wire_search_options(self: &Rc<Self>, field: &SearchField) {
        field.leave_on_click_outside(&self.window);
        let options = Rc::new(field.options.clone());
        let popover = field
            .options
            .button
            .popover()
            .expect("options have a popover");
        let (w, form, entry) = (self.clone(), options.clone(), field.entry.clone());
        popover.connect_show(move |_| {
            let (w, form, query) = (w.clone(), form.clone(), entry.text().to_string());
            glib::spawn_future_local(async move {
                match w.core.call("search.parse", json!({ "query": query })).await {
                    Ok(fields) => form.fill(&fields),
                    Err(err) => w.toasts.add_toast(adw::Toast::new(&err)),
                }
            });
        });
        let (w, form, entry) = (self.clone(), options.clone(), field.entry.clone());
        field.options.search.connect_clicked(move |_| {
            let (w, form, entry, popover) =
                (w.clone(), form.clone(), entry.clone(), popover.clone());
            glib::spawn_future_local(async move {
                match w
                    .core
                    .call("search.build", json!({ "fields": form.fields() }))
                    .await
                {
                    Ok(result) => {
                        popover.popdown();
                        entry.set_text(result["query"].as_str().unwrap_or_default());
                        entry.grab_focus();
                    }
                    Err(err) => w.toasts.add_toast(adw::Toast::new(&err)),
                }
            });
        });
    }

    /// The query the options describe, for a caller that does more with it
    /// than the field (the board's "Save Search as Column").
    pub(super) async fn built_query(&self, field: &SearchField) -> Option<String> {
        let result = self
            .core
            .call("search.build", json!({ "fields": field.options.fields() }))
            .await;
        match result {
            Ok(result) => Some(result["query"].as_str().unwrap_or_default().to_string()),
            Err(err) => {
                self.toasts.add_toast(adw::Toast::new(&err));
                None
            }
        }
    }
}
