//! The keyboard shortcuts, listed.

use super::Window;
use gtk::glib;
use gtk::prelude::*;

/// The keys that work in the main window, by what they are for. The ones
/// GTK sets by action are in `add_actions`.
const GROUPS: [(&str, &[(&str, &str)]); 4] = [
    (
        "General",
        &[
            ("Search", "<Control>f"),
            ("Command Palette", "<Control>k"),
            ("Preferences", "<Control>comma"),
            ("Keyboard Shortcuts", "<Control>question"),
            ("Main Menu", "F10"),
            ("Quit", "<Control>q"),
        ],
    ),
    (
        "Messages",
        &[
            ("New Message", "<Control>n"),
            ("Send, or Finish a Form", "<Control>Return"),
        ],
    ),
    (
        "Conversations",
        &[
            ("Next Tab", "<Control>Tab"),
            ("Previous Tab", "<Control><Shift>Tab"),
            ("Close Tab", "<Control>w"),
        ],
    ),
    (
        "Board",
        &[("Close the Conversation Beside the Board", "Escape")],
    ),
];

fn xml() -> String {
    let mut xml = String::from(
        "<interface><object class='GtkShortcutsWindow' id='shortcuts'>\
         <property name='modal'>1</property><child><object class='GtkShortcutsSection'>\
         <property name='section-name'>shortcuts</property>",
    );
    for (title, keys) in GROUPS {
        xml.push_str(&format!(
            "<child><object class='GtkShortcutsGroup'><property name='title'>{title}</property>"
        ));
        for (title, key) in keys {
            xml.push_str(&format!(
                "<child><object class='GtkShortcutsShortcut'><property name='title'>{title}\
                 </property><property name='accelerator'>{}</property></object></child>",
                glib::markup_escape_text(key)
            ));
        }
        xml.push_str("</object></child>");
    }
    xml.push_str("</object></child></object></interface>");
    xml
}

impl Window {
    pub fn show_shortcuts(&self) {
        let builder = gtk::Builder::from_string(&xml());
        if let Some(window) = builder.object::<gtk::Window>("shortcuts") {
            window.set_transient_for(Some(&self.window));
            window.present();
        }
    }
}
