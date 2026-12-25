//! The keyboard shortcuts, listed.

use super::Window;
use super::hotkeys::{GROUPS, OVERRIDES, SHORTCUTS};
use gtk::glib;
use gtk::prelude::*;
use serde_json::Value;

/// The keys that can't be changed, by what they are for; the others are in
/// `hotkeys`.
const FIXED: [(&str, &[(&str, &str)]); 3] = [
    ("General", &[("Main Menu", "F10")]),
    (
        "Conversations",
        &[
            ("Next Tab", "<Control>Tab"),
            ("Previous Tab", "<Control><Shift>Tab"),
            ("Close the Conversation Beside the Board", "Escape"),
        ],
    ),
    ("Reading", &[("Send, or Finish a Form", "<Control>Return")]),
];

fn xml(overrides: &Value) -> String {
    let mut xml = String::from(
        "<interface><object class='GtkShortcutsWindow' id='shortcuts'>\
         <property name='modal'>1</property><child><object class='GtkShortcutsSection'>\
         <property name='section-name'>shortcuts</property>\
         <property name='max-height'>26</property>",
    );
    for group in GROUPS {
        xml.push_str(&format!(
            "<child><object class='GtkShortcutsGroup'><property name='title'>{group}</property>"
        ));
        let set = SHORTCUTS
            .iter()
            .filter(|known| known.group == group)
            .map(|known| (known.title, known.chord(overrides).accelerator()));
        let fixed = FIXED
            .iter()
            .filter(|(title, _)| *title == group)
            .flat_map(|(_, keys)| keys.iter())
            .map(|(title, key)| (*title, key.to_string()));
        for (title, key) in set.chain(fixed) {
            xml.push_str(&format!(
                "<child><object class='GtkShortcutsShortcut'><property name='title'>{title}\
                 </property><property name='accelerator'>{}</property></object></child>",
                glib::markup_escape_text(&key)
            ));
        }
        xml.push_str("</object></child>");
    }
    xml.push_str("</object></child></object></interface>");
    xml
}

impl Window {
    pub fn show_shortcuts(&self) {
        let builder = gtk::Builder::from_string(&xml(&self.prefs.get(OVERRIDES)));
        if let Some(window) = builder.object::<gtk::Window>("shortcuts") {
            window.set_transient_for(Some(&self.window));
            window.present();
        }
    }
}
