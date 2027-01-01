//! Finishing a form from the keyboard, the same in every form, as Meron
//! does: in a field of more than one line Enter starts a new line, so
//! Ctrl+Enter presses the form's main button (Send, Done) instead, from any
//! of its fields, and not while that button is disabled. Meron's
//! spec/forms.json describes this for every frontend; the tests below replay
//! it against [`outcome`], and check that every form goes through
//! [`submit_on_shortcut`] rather than a key check of its own.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

/// Whether what is typed in an open form differs from what it opened with.
type Changed = Rc<dyn Fn() -> bool>;

/// What is in fields, each told by its address.
type Typed = Vec<(usize, String)>;

thread_local! {
    /// The forms that ask before they are closed.
    static ASKING: RefCell<Vec<(glib::WeakRef<adw::Dialog>, Changed)>> = RefCell::default();
}

/// What is typed in the fields of `root`, in their order, each with which one
/// it is in. An empty field says nothing: one may come with a choice made.
fn typed_in(root: &gtk::Widget) -> Typed {
    let mut typed = Vec::new();
    let mut look = vec![root.clone()];
    while let Some(widget) = look.pop() {
        let text = if let Some(field) = widget.downcast_ref::<gtk::Text>() {
            field.text().to_string()
        } else if let Some(field) = widget.downcast_ref::<gtk::TextView>() {
            let buffer = field.buffer();
            let (start, end) = buffer.bounds();
            buffer.text(&start, &end, false).to_string()
        } else if widget.has_css_class("recipient-chip") {
            // Told by its field: chips are drawn anew with every change.
            let field = widget.parent().map_or(0, |field| field.as_ptr() as usize);
            let entry = widget.tooltip_text().unwrap_or_default();
            typed.push((field, entry.to_string()));
            continue;
        } else {
            let mut child = widget.last_child();
            while let Some(next) = child {
                child = next.prev_sibling();
                look.push(next);
            }
            continue;
        };
        if !text.is_empty() {
            typed.push((widget.as_ptr() as usize, text));
        }
    }
    typed
}

/// Have `dialog` ask before Escape or the like closes it with something typed
/// in `fields` since it was opened. [`adw::Dialog::force_close`] doesn't ask.
pub fn ask_before_losing(dialog: &adw::Dialog, fields: &impl IsA<gtk::Widget>) {
    let opened: Rc<RefCell<Option<Typed>>> = Rc::default();
    let fields = fields.upcast_ref::<gtk::Widget>().downgrade();
    let changed: Changed = {
        let (opened, fields) = (opened.clone(), fields.clone());
        Rc::new(move || match (&*opened.borrow(), fields.upgrade()) {
            (Some(opened), Some(fields)) => *opened != typed_in(&fields),
            _ => false,
        })
    };
    // Once it is filled in: some of that is done after it is made.
    dialog.connect_map(move |_| {
        let (opened, fields) = (opened.clone(), fields.clone());
        glib::idle_add_local_once(move || {
            if let Some(fields) = fields.upgrade() {
                opened.borrow_mut().get_or_insert_with(|| typed_in(&fields));
            }
        });
    });
    ASKING.with_borrow_mut(|asking| {
        asking.retain(|(dialog, _)| dialog.upgrade().is_some());
        asking.push((dialog.downgrade(), changed.clone()));
    });
    dialog.connect_closed(|closed| {
        ASKING.with_borrow_mut(|asking| {
            asking.retain(|(dialog, _)| dialog.upgrade().is_some_and(|dialog| dialog != *closed));
        });
    });
    dialog.set_can_close(false);
    let asked = Rc::new(Cell::new(false));
    dialog.connect_close_attempt(move |dialog| {
        if !changed() {
            dialog.force_close();
            return;
        }
        if asked.replace(true) {
            return;
        }
        let (dialog, asked) = (dialog.clone(), asked.clone());
        glib::spawn_future_local(async move {
            if sure_to_lose(&dialog).await {
                dialog.force_close();
            }
            asked.set(false);
        });
    });
}

/// Whether to go on, losing what was typed.
pub async fn sure_to_lose(parent: &impl IsA<gtk::Widget>) -> bool {
    crate::ask::confirm(
        parent,
        crate::i18n::t("contacts.notesUnsaved"),
        "",
        crate::i18n::t("contacts.notesDiscard"),
        true,
    )
    .await
}

/// Whether something is typed in an open form.
pub fn any_changed() -> bool {
    ASKING.with_borrow(|asking| {
        asking
            .iter()
            .any(|(dialog, changed)| dialog.upgrade().is_some() && changed())
    })
}

/// What a key pressed in a form does.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// Presses the main button.
    Submit,
    /// Taken, so no line break is typed, but the button stays unpressed.
    Nothing,
    /// Left to the field: Enter types a line break there, and an input
    /// method putting together a character gets the key.
    Field,
}

/// Whether `key` with `modifiers` is the shortcut: Ctrl+Enter, with no other
/// modifier, so Shift+Ctrl+Enter is not.
fn is_shortcut(key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    let held = modifiers
        & (gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK);
    matches!(
        key,
        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
    ) && held == gdk::ModifierType::CONTROL_MASK
}

/// What the key does, given whether an input method is putting together a
/// character, and whether the main button is enabled.
fn outcome(key: gdk::Key, modifiers: gdk::ModifierType, composing: bool, enabled: bool) -> Outcome {
    if !is_shortcut(key, modifiers) || composing {
        Outcome::Field
    } else if !enabled {
        Outcome::Nothing
    } else {
        Outcome::Submit
    }
}

/// Fields of a form, each with whether an input method is putting together
/// a character in it: the preedit text it shows, not yet typed.
type Composing = Rc<RefCell<Vec<(glib::WeakRef<gtk::Widget>, Rc<Cell<bool>>)>>>;

/// Follows `field`'s preedit text, once, if it is a field an input method
/// types into: a text view, or the text inside an entry.
fn follow_preedit(composing: &Composing, field: &gtk::Widget) {
    let mut fields = composing.borrow_mut();
    fields.retain(|(weak, _)| weak.upgrade().is_some());
    if fields
        .iter()
        .any(|(weak, _)| weak.upgrade().as_ref() == Some(field))
    {
        return;
    }
    let state = Rc::new(Cell::new(false));
    let set = {
        let state = state.clone();
        move |preedit: &str| state.set(!preedit.is_empty())
    };
    if let Some(text) = field.downcast_ref::<gtk::TextView>() {
        text.connect_preedit_changed(move |_, preedit| set(preedit));
    } else if let Some(text) = field.downcast_ref::<gtk::Text>() {
        text.connect_preedit_changed(move |_, preedit| set(preedit));
    } else {
        return;
    }
    fields.push((field.downgrade(), state));
}

/// Whether an input method is putting together a character in `field`.
fn is_composing(composing: &Composing, field: &gtk::Widget) -> bool {
    composing
        .borrow()
        .iter()
        .any(|(weak, state)| weak.upgrade().as_ref() == Some(field) && state.get())
}

/// Every field under `widget`, itself included.
fn follow_all(composing: &Composing, widget: &gtk::Widget) {
    follow_preedit(composing, widget);
    let mut child = widget.first_child();
    while let Some(widget) = child {
        follow_all(composing, &widget);
        child = widget.next_sibling();
    }
}

/// Follows the fields of `form` while it is shown: all those it holds then,
/// and any that takes the focus later, before an input method can type in
/// it. Fields need no key pressed first, which an input method on Wayland
/// may keep from the app.
fn follow_focus(composing: &Composing, form: &gtk::Widget) {
    let watching: Rc<RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>> = Rc::default();
    form.connect_map({
        let (composing, watching) = (composing.clone(), watching.clone());
        move |form| {
            follow_all(&composing, form);
            let Some(window) = form.root().and_downcast::<gtk::Window>() else {
                return;
            };
            let form = form.downgrade();
            let composing = composing.clone();
            let handler = window.connect_focus_widget_notify(move |window| {
                let (Some(form), Some(focus)) = (form.upgrade(), GtkWindowExt::focus(window))
                else {
                    return;
                };
                if focus.is_ancestor(&form) {
                    follow_preedit(&composing, &focus);
                }
            });
            if let Some((window, handler)) = watching.replace(Some((window, handler))) {
                window.disconnect(handler);
            }
        }
    });
    form.connect_unmap(move |_| {
        if let Some((window, handler)) = watching.take() {
            window.disconnect(handler);
        }
    });
}

/// Makes Ctrl+Enter anywhere in `form` press `button`, as a click would: the
/// one place every form in this app finishes from the keyboard.
pub fn submit_on_shortcut(form: &impl IsA<gtk::Widget>, button: &impl IsA<gtk::Button>) {
    submit_on_enter(form, button, || false);
}

/// Whether `key` is Enter alone.
fn is_enter(key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    is_shortcut(key, modifiers | gdk::ModifierType::CONTROL_MASK)
        && !modifiers.contains(gdk::ModifierType::CONTROL_MASK)
}

/// The same, and with Enter alone too in the form's text while `enter` says
/// so: the quick reply's, as Meron's "Send message with" has it.
pub fn submit_on_enter(
    form: &impl IsA<gtk::Widget>,
    button: &impl IsA<gtk::Button>,
    enter: impl Fn() -> bool + 'static,
) {
    let form = form.upcast_ref::<gtk::Widget>();
    let composing = Composing::default();
    follow_all(&composing, form);
    follow_focus(&composing, form);
    let keys = gtk::EventControllerKey::new();
    // Ahead of the text view, which would type Ctrl+Enter as a line break.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let button = button.upcast_ref::<gtk::Button>().downgrade();
    keys.connect_key_pressed(move |keys, key, _, modifiers| {
        let focus = keys
            .widget()
            .and_then(|form| form.root())
            .and_then(|root| root.focus());
        let Some(button) = button.upgrade() else {
            return glib::Propagation::Proceed;
        };
        // On a button, Enter alone presses that button.
        let alone = is_enter(key, modifiers)
            && focus
                .as_ref()
                .is_some_and(|focus| focus.is::<gtk::TextView>())
            && enter();
        if !alone && !is_shortcut(key, modifiers) {
            return glib::Propagation::Proceed;
        }
        let modifiers = if alone {
            gdk::ModifierType::CONTROL_MASK
        } else {
            modifiers
        };
        let composing = focus.is_some_and(|focus| is_composing(&composing, &focus));
        match outcome(key, modifiers, composing, button.is_sensitive()) {
            Outcome::Submit => {
                button.emit_clicked();
                glib::Propagation::Stop
            }
            Outcome::Nothing => glib::Propagation::Stop,
            Outcome::Field => glib::Propagation::Proceed,
        }
    });
    form.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Meron's spec/forms.json, from the checkout this is built against.
    fn spec() -> Value {
        let path = concat!(env!("MERON_DIR"), "/spec/forms.json");
        let text = std::fs::read_to_string(path).unwrap_or_else(|err| {
            panic!("{path}: {err}; build against a Meron commit that has it (see meron.rev)")
        });
        serde_json::from_str(&text).expect("spec/forms.json is JSON")
    }

    fn applies(item: &Value) -> bool {
        item["frontends"]
            .as_array()
            .is_none_or(|frontends| frontends.iter().any(|name| name == "gnome"))
    }

    /// "Shift+Ctrl+Enter" and the like, as GTK reports them.
    fn keys(press: &str) -> (gdk::Key, gdk::ModifierType) {
        let mut modifiers = gdk::ModifierType::empty();
        let mut key = gdk::Key::VoidSymbol;
        for part in press.split('+') {
            match part {
                "Ctrl" => modifiers |= gdk::ModifierType::CONTROL_MASK,
                "Shift" => modifiers |= gdk::ModifierType::SHIFT_MASK,
                "Alt" => modifiers |= gdk::ModifierType::ALT_MASK,
                "Enter" => key = gdk::Key::Return,
                other => panic!("unknown key {other}"),
            }
        }
        (key, modifiers)
    }

    #[test]
    fn keys_follow_merons_spec() {
        let spec = spec();
        for scenario in spec["keys"]
            .as_array()
            .expect("keys")
            .iter()
            .filter(|s| applies(s))
        {
            let name = scenario["name"].as_str().unwrap_or_default();
            let (key, modifiers) = keys(scenario["press"].as_str().expect("press"));
            let composing = scenario["composing"].as_bool().unwrap_or(false);
            let enabled = scenario["button"].as_str() != Some("disabled");
            let outcome = outcome(key, modifiers, composing, enabled);
            match scenario["result"].as_str() {
                Some("submit") => assert_eq!(outcome, Outcome::Submit, "{name}"),
                // Enter is left to the field, which types the line break.
                Some("newLine") => assert_eq!(outcome, Outcome::Field, "{name}"),
                // The spec's "nothing" is only that the button stays
                // unpressed: a key that isn't the shortcut is still the
                // field's, as in the desktop app.
                Some("nothing") => assert_ne!(outcome, Outcome::Submit, "{name}"),
                other => panic!("{name}: unknown result {other:?}"),
            }
        }
    }

    /// Where each of the spec's forms is here.
    const FORMS: &[(&str, &str)] = &[
        ("new mail", "compose.rs"),
        ("quick reply", "quick_reply.rs"),
        ("task details", "task_editor.rs"),
        ("rule import", "rules.rs"),
        ("calendar event", "events.rs"),
        ("contact note", "contacts.rs"),
        ("contact", "contacts.rs"),
    ];
    /// Forms with a field of several lines that Meron's spec doesn't list: the
    /// account's signature, which the other apps edit as rich text, and a
    /// chat's messages, which Enter alone sends.
    const OWN_FORMS: &[&str] = &["account_settings.rs", "chat_compose.rs"];
    /// The spec's forms that have no field of several lines here: a join code
    /// is pasted into one line, where Enter joins.
    const NOT_HERE: &[&str] = &["sync join code"];

    fn source(file: &str) -> String {
        let path = format!("{}/src/{file}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"))
    }

    fn handled(source: &str) -> bool {
        source.contains("forms::submit_on_shortcut(") || source.contains("forms::submit_on_enter(")
    }

    #[test]
    fn enter_alone_is_enter_with_nothing_held() {
        let none = gdk::ModifierType::empty();
        assert!(is_enter(gdk::Key::Return, none) && is_enter(gdk::Key::KP_Enter, none));
        for held in [
            gdk::ModifierType::SHIFT_MASK,
            gdk::ModifierType::CONTROL_MASK,
        ] {
            assert!(!is_enter(gdk::Key::Return, held));
        }
        assert!(!is_enter(gdk::Key::a, none));
    }

    #[test]
    fn every_form_in_merons_spec_goes_through_the_shared_handling() {
        let spec = spec();
        for form in spec["forms"]
            .as_array()
            .expect("forms")
            .iter()
            .filter(|f| applies(f))
        {
            let name = form["name"].as_str().expect("name");
            if NOT_HERE.contains(&name) {
                continue;
            }
            let (_, file) = FORMS
                .iter()
                .find(|(form, _)| *form == name)
                .unwrap_or_else(|| panic!("{name}: say where it is, or that it isn't here"));
            assert!(
                handled(&source(file)),
                "{name} ({file}) finishes on Ctrl+Enter through forms::submit_on_shortcut"
            );
        }
    }

    #[test]
    fn every_field_of_several_lines_is_in_a_listed_form() {
        let dir = format!("{}/src", env!("CARGO_MANIFEST_DIR"));
        let mut unlisted = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("src") {
            let file = entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name");
            if !file.ends_with(".rs") || file == "forms.rs" {
                continue;
            }
            let text = source(&file);
            let own = OWN_FORMS.contains(&file.as_str());
            assert!(
                !own || handled(&text),
                "{file} finishes on Ctrl+Enter through forms::submit_on_shortcut"
            );
            let several_lines =
                text.contains("gtk::TextView::builder()") || text.contains("gtk::TextView::new(");
            if several_lines && !own && !FORMS.iter().any(|(_, listed)| *listed == file) {
                unlisted.push(file);
            }
        }
        assert!(
            unlisted.is_empty(),
            "fields of several lines outside a listed form: {unlisted:?}"
        );
    }
}
