//! The tray icon, as in Meron, where the desktop has a tray: KDE and others
//! do, GNOME with an extension such as AppIndicator. It is a StatusNotifierItem
//! on the session bus, with its menu beside it (com.canonical.dbusmenu).

use super::here::{BACKGROUND, MONOCHROME_TRAY};
use super::i18n::{Msg, msg, t, tf};
use super::{APP_NAME, Window};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// Where trays look, given only the name of who is on the bus.
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/StatusNotifierItem/Menu";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";

const INTERFACES: &str = r#"<node>
<interface name="org.kde.StatusNotifierItem">
  <property name="Category" type="s" access="read"/>
  <property name="Id" type="s" access="read"/>
  <property name="Title" type="s" access="read"/>
  <property name="Status" type="s" access="read"/>
  <property name="WindowId" type="i" access="read"/>
  <property name="IconName" type="s" access="read"/>
  <property name="IconThemePath" type="s" access="read"/>
  <property name="IconPixmap" type="a(iiay)" access="read"/>
  <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
  <property name="ItemIsMenu" type="b" access="read"/>
  <property name="Menu" type="o" access="read"/>
  <method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="SecondaryActivate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="ContextMenu"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="Scroll"><arg type="i" direction="in"/><arg type="s" direction="in"/></method>
  <method name="ProvideXdgActivationToken"><arg type="s" direction="in"/></method>
  <signal name="NewIcon"/>
  <signal name="NewToolTip"/>
</interface>
<interface name="com.canonical.dbusmenu">
  <property name="Version" type="u" access="read"/>
  <property name="TextDirection" type="s" access="read"/>
  <property name="Status" type="s" access="read"/>
  <property name="IconThemePath" type="as" access="read"/>
  <method name="GetLayout">
    <arg type="i" direction="in"/><arg type="i" direction="in"/><arg type="as" direction="in"/>
    <arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/>
  </method>
  <method name="GetGroupProperties">
    <arg type="ai" direction="in"/><arg type="as" direction="in"/>
    <arg type="a(ia{sv})" direction="out"/>
  </method>
  <method name="GetProperty">
    <arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
  </method>
  <method name="Event">
    <arg type="i" direction="in"/><arg type="s" direction="in"/>
    <arg type="v" direction="in"/><arg type="u" direction="in"/>
  </method>
  <method name="EventGroup">
    <arg type="a(isvu)" direction="in"/><arg type="ai" direction="out"/>
  </method>
  <method name="AboutToShow"><arg type="i" direction="in"/><arg type="b" direction="out"/></method>
  <method name="AboutToShowGroup">
    <arg type="ai" direction="in"/><arg type="ai" direction="out"/><arg type="ai" direction="out"/>
  </method>
  <signal name="LayoutUpdated"><arg type="u"/><arg type="i"/></signal>
</interface>
</node>"#;

macro_rules! icon {
    ($name:literal, $file:literal) => {
        (
            $name,
            include_bytes!(concat!(env!("MERON_DIR"), "/desktop/build/", $file)).as_slice(),
        )
    };
}

/// Named by what they are, for the tray to look up in a folder of ours. The
/// symbolic ones take the panel's color.
const ICONS: [(&str, &[u8]); 4] = [
    icon!(
        "jp.nonbili.meron.gnome-tray-symbolic.svg",
        "tray-symbolic.svg"
    ),
    icon!(
        "jp.nonbili.meron.gnome-tray-unread-symbolic.svg",
        "tray-unread-symbolic.svg"
    ),
    icon!("jp.nonbili.meron.gnome-tray.png", "tray-color.png"),
    icon!(
        "jp.nonbili.meron.gnome-tray-unread.png",
        "tray-color-unread.png"
    ),
];
/// For trays that take no name; gray, to be seen on any panel.
const MONOCHROME: [&[u8]; 2] = [
    include_bytes!(concat!(
        env!("MERON_DIR"),
        "/desktop/build/tray-fallback-mono.png"
    )),
    include_bytes!(concat!(
        env!("MERON_DIR"),
        "/desktop/build/tray-fallback-mono-unread.png"
    )),
];

/// The menu, in Meron's order; no label is a line between.
const ENTRIES: [(i32, Option<Msg>); 6] = [
    (3, Some(msg("tray.showMeron"))),
    (4, Some(msg("tray.hideToTray"))),
    (2, None),
    (1, Some(msg("composer.actions.newMessage"))),
    (5, None),
    (6, Some(msg("tray.quitMeron"))),
];

type Properties = HashMap<String, glib::Variant>;
/// Width, height, and the pixels as ARGB.
type Pixmap = (i32, i32, Vec<u8>);

#[derive(Default)]
pub struct Tray {
    connection: RefCell<Option<gio::DBusConnection>>,
    /// The service that trays ask took the icon.
    registered: Cell<bool>,
    /// A tray is there to show the icon.
    hosted: Cell<bool>,
    unread: Cell<u64>,
    monochrome: Cell<bool>,
    /// Lets the window come forward, given by the tray before a click.
    token: RefCell<Option<String>>,
    /// Counts the times it was asked whether a tray is there.
    looks: Cell<u64>,
    /// What is on the bus, for as long as the window is.
    offered: RefCell<Vec<gio::RegistrationId>>,
    watch: RefCell<Option<gio::WatcherId>>,
    hosts: RefCell<Option<gio::SignalSubscription>>,
}

impl Tray {
    /// Off the bus, as the window closes for good.
    fn leave(&self) {
        self.next_look();
        self.registered.set(false);
        self.hosted.set(false);
        self.hosts.take();
        if let Some(watch) = self.watch.take() {
            gio::bus_unwatch_name(watch);
        }
        if let Some(connection) = self.connection.take() {
            for id in self.offered.take() {
                let _ = connection.unregister_object(id);
            }
        }
    }

    pub fn is_hosted(&self) -> bool {
        self.hosted.get()
    }

    fn next_look(&self) -> u64 {
        self.looks.set(self.looks.get() + 1);
        self.looks.get()
    }

    fn announce(&self, signal: &str) {
        if let Some(connection) = &*self.connection.borrow() {
            let _ = connection.emit_signal(None, ITEM_PATH, ITEM, signal, None);
        }
    }

    pub fn set_unread(&self, unread: u64) {
        let before = self.unread.replace(unread);
        if (before > 0) != (unread > 0) {
            self.announce("NewIcon");
        }
        if before != unread {
            self.announce("NewToolTip");
        }
    }

    /// `root` is where the icon files go.
    fn property(&self, name: &str, root: PathBuf) -> Option<glib::Variant> {
        let unread = self.unread.get();
        let icon = icon_name(unread > 0, self.monochrome.get());
        Some(match name {
            "Category" => "Communications".to_variant(),
            "Id" => super::APP_ID.to_variant(),
            "Title" => APP_NAME.to_variant(),
            "Status" => "Active".to_variant(),
            "WindowId" => 0i32.to_variant(),
            // A name that can't be found would hide the picture.
            "IconName" => icon_folder(root).map_or("", |_| icon).to_variant(),
            "IconThemePath" => icon_folder(root)
                .map(|folder| folder.to_string_lossy().into_owned())
                .unwrap_or_default()
                .to_variant(),
            "IconPixmap" => pixmap(unread > 0, self.monochrome.get()).to_variant(),
            "ToolTip" => {
                let more = match unread {
                    0 => String::new(),
                    unread => tf("chats.unread", &[("count", &unread)]),
                };
                (String::new(), Vec::<Pixmap>::new(), APP_NAME, more).to_variant()
            }
            "ItemIsMenu" => false.to_variant(),
            "Menu" => glib::variant::ObjectPath::try_from(MENU_PATH.to_string())
                .ok()?
                .to_variant(),
            _ => return None,
        })
    }
}

fn icon_name(unread: bool, monochrome: bool) -> &'static str {
    match (unread, monochrome) {
        (false, true) => "jp.nonbili.meron.gnome-tray-symbolic",
        (true, true) => "jp.nonbili.meron.gnome-tray-unread-symbolic",
        (false, false) => "jp.nonbili.meron.gnome-tray",
        (true, false) => "jp.nonbili.meron.gnome-tray-unread",
    }
}

fn pixmap(unread: bool, monochrome: bool) -> Vec<Pixmap> {
    let png = if monochrome {
        MONOCHROME[usize::from(unread)]
    } else {
        ICONS[2 + usize::from(unread)].1
    };
    let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_static(png)) else {
        return Vec::new();
    };
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::A8r8g8b8);
    let (bytes, stride) = downloader.download_bytes();
    let width = texture.width() as usize * 4;
    let rows = bytes.chunks(stride).flat_map(|row| &row[..width]);
    vec![(texture.width(), texture.height(), rows.copied().collect())]
}

/// The icons as files under `root`, written again should they be gone. A
/// folder for each version, as trays keep what they once read from a path.
fn icon_folder(root: PathBuf) -> Option<PathBuf> {
    let folder = root.join(env!("CARGO_PKG_VERSION"));
    for (name, data) in ICONS {
        let path = folder.join(name);
        let there = std::fs::metadata(&path).is_ok_and(|file| file.len() == data.len() as u64);
        if !there {
            std::fs::create_dir_all(&folder).ok()?;
            std::fs::write(&path, data).ok()?;
        }
    }
    Some(folder)
}

fn entry_properties(id: i32) -> Option<Properties> {
    if id == 0 {
        let submenu = ("children-display".to_string(), "submenu".to_variant());
        return Some(Properties::from([submenu]));
    }
    let (_, label) = ENTRIES.iter().find(|(entry, _)| *entry == id)?;
    let property = match label {
        None => ("type".to_string(), "separator".to_variant()),
        Some(label) => ("label".to_string(), label.t().to_variant()),
    };
    Some(Properties::from([property]))
}

/// The menu from `parent` down; `depth` 0 leaves out what is below.
fn layout(parent: i32, depth: i32) -> Option<glib::Variant> {
    let properties = entry_properties(parent)?;
    let below: Vec<glib::Variant> = if parent == 0 && depth != 0 {
        let entries = ENTRIES.iter();
        entries.filter_map(|(id, _)| layout(*id, 0)).collect()
    } else {
        Vec::new()
    };
    Some((parent, properties, below).to_variant())
}

impl Window {
    // feature: app.tray
    pub fn wire_tray(self: &Rc<Self>) {
        self.tray
            .monochrome
            .set(self.here.get(MONOCHROME_TRAY) != false);
        let app = self.window.application();
        // Not as this is dropped: actions of the window hold on to it.
        let w = Rc::downgrade(self);
        self.window.connect_destroy(move |_| {
            if let Some(w) = w.upgrade() {
                w.tray.leave();
            }
        });
        let Some(connection) = app.and_then(|app| app.dbus_connection()) else {
            return;
        };
        self.tray.connection.replace(Some(connection.clone()));
        if let Err(err) = self.offer_tray_icon(&connection) {
            eprintln!("meron-gnome: no tray icon: {err}");
            return;
        }
        // A tray may come later, or start anew.
        let (came, gone) = (Rc::downgrade(self), Rc::downgrade(self));
        let watch = gio::bus_watch_name_on_connection(
            &connection,
            WATCHER,
            gio::BusNameWatcherFlags::NONE,
            move |_, _, _| {
                if let Some(w) = came.upgrade() {
                    w.look_for_tray();
                }
            },
            move |_, _| {
                if let Some(w) = gone.upgrade() {
                    w.tray.next_look();
                    w.tray.registered.set(false);
                    w.tray.hosted.set(false);
                }
            },
        );
        self.tray.watch.replace(Some(watch));
        // The service can go on with no tray in any panel.
        let w = Rc::downgrade(self);
        let hosts = connection.subscribe_to_signal(
            Some(WATCHER),
            Some(WATCHER),
            None,
            Some(WATCHER_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if signal.signal_name.starts_with("StatusNotifierHost")
                    && let Some(w) = w.upgrade()
                {
                    w.look_for_tray();
                }
            },
        );
        self.tray.hosts.replace(Some(hosts));
    }

    /// Offer the icon, unless it was taken, and learn whether a tray shows it.
    fn look_for_tray(self: &Rc<Self>) {
        let Some(connection) = self.tray.connection.borrow().clone() else {
            return;
        };
        // Only the latest answer counts: the tray may be gone by then.
        let look = self.tray.next_look();
        let known = self.tray.registered.get();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let ask = |interface: &'static str, method: &'static str, params: glib::Variant| {
                connection.call_future(
                    Some(WATCHER),
                    WATCHER_PATH,
                    interface,
                    method,
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    -1,
                )
            };
            let mut registered = known;
            if !registered {
                let name = connection.unique_name().unwrap_or_default();
                let offered = ask(
                    WATCHER,
                    "RegisterStatusNotifierItem",
                    (name.as_str(),).to_variant(),
                );
                registered = offered.await.is_ok();
            }
            let mut hosted = registered;
            if registered {
                let host = (WATCHER, "IsStatusNotifierHostRegistered").to_variant();
                let answer = ask("org.freedesktop.DBus.Properties", "Get", host).await;
                // One that doesn't tell took the icon all the same.
                hosted = answer
                    .ok()
                    .and_then(|answer| answer.child_value(0).as_variant()?.get::<bool>())
                    .unwrap_or(true);
            }
            if let Some(w) = w.upgrade()
                && w.tray.looks.get() == look
            {
                w.tray.registered.set(registered);
                w.tray.hosted.set(hosted);
            }
        });
    }

    fn offer_tray_icon(
        self: &Rc<Self>,
        connection: &gio::DBusConnection,
    ) -> Result<(), glib::Error> {
        let node = gio::DBusNodeInfo::for_xml(INTERFACES)?;
        let interface = |name: &str| node.lookup_interface(name).expect("it is in the text");
        let (w, asked) = (Rc::downgrade(self), Rc::downgrade(self));
        let item = connection
            .register_object(ITEM_PATH, &interface(ITEM))
            .method_call(move |_, _, _, _, method, params, invocation| {
                if let Some(w) = w.upgrade() {
                    match method {
                        "Activate" => w.show_from_tray(),
                        "ProvideXdgActivationToken" => {
                            let token = params.child_value(0).get::<String>();
                            w.tray.token.replace(token);
                        }
                        // The menu is the tray's to show, and there is
                        // nothing to scroll.
                        _ => {}
                    }
                }
                invocation.return_value(None);
            })
            .property(move |_, _, _, _, name| {
                let value = asked
                    .upgrade()
                    .and_then(|w| w.tray.property(name, w.core.profile.tray_icons()));
                value.unwrap_or_else(|| "".to_variant())
            })
            .build()?;
        self.tray.offered.borrow_mut().push(item);
        let w = Rc::downgrade(self);
        let menu = connection
            .register_object(MENU_PATH, &interface(MENU))
            .method_call(move |_, _, _, _, method, params, invocation| {
                match menu_answer(&w, method, &params) {
                    Some(answer) => invocation.return_value(Some(&answer)),
                    None => invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "There is no such entry",
                    ),
                }
            })
            .property(|_, _, _, _, name| match name {
                "Version" => 3u32.to_variant(),
                "TextDirection" => match gtk::Widget::default_direction() {
                    gtk::TextDirection::Rtl => "rtl".to_variant(),
                    _ => "ltr".to_variant(),
                },
                "Status" => "normal".to_variant(),
                _ => Vec::<String>::new().to_variant(),
            })
            .build()?;
        self.tray.offered.borrow_mut().push(menu);
        Ok(())
    }

    /// Whether closing the window leaves the app running: as chosen, or as in
    /// Meron where the tray shows that it does.
    pub fn keeps_running(&self) -> bool {
        let chosen = self.here.get(BACKGROUND).as_bool();
        chosen.unwrap_or(self.tray.is_hosted())
    }

    fn show_from_tray(&self) {
        if let Some(token) = self.tray.token.take() {
            self.window.set_startup_id(&token);
        }
        self.window.present();
    }

    fn tray_entry_chosen(self: &Rc<Self>, id: i32) {
        match id {
            1 => {
                self.show_from_tray();
                // Otherwise the window says why nothing can be written.
                if !self.blocked.get() {
                    let _ = WidgetExt::activate_action(&self.window, "win.compose", None);
                }
            }
            3 => self.show_from_tray(),
            4 => self.go_to_background(),
            6 => self.quit(),
            _ => {}
        }
    }

    /// The switch in Preferences, where there is a tray.
    pub fn monochrome_tray_row(self: &Rc<Self>) -> Option<adw::SwitchRow> {
        if !self.tray.is_hosted() {
            return None;
        }
        let row = adw::SwitchRow::builder()
            .title(t("settings.appearance.monochromeTrayIcon"))
            .subtitle(t("settings.appearance.monochromeTrayIconHint"))
            .active(self.tray.monochrome.get())
            .build();
        let w = Rc::downgrade(self);
        row.connect_active_notify(move |row| {
            if let Some(w) = w.upgrade() {
                w.keep_here(MONOCHROME_TRAY, json!(row.is_active()));
                w.tray.monochrome.set(row.is_active());
                w.tray.announce("NewIcon");
            }
        });
        Some(row)
    }
}

/// What the menu answers; none for an entry it lacks.
fn menu_answer(w: &Weak<Window>, method: &str, params: &glib::Variant) -> Option<glib::Variant> {
    let choose = |id: i32, event: &str| {
        if event != "clicked" {
            return;
        }
        // After the answer: quitting would leave the tray without one.
        let w = w.clone();
        glib::idle_add_local_once(move || {
            if let Some(w) = w.upgrade() {
                w.tray_entry_chosen(id);
            }
        });
    };
    Some(match method {
        "GetLayout" => {
            let (parent, depth, _) = params.get::<(i32, i32, Vec<String>)>()?;
            let menu = layout(parent, depth)?;
            glib::Variant::tuple_from_iter([1u32.to_variant(), menu])
        }
        "GetGroupProperties" => {
            let (mut ids, _) = params.get::<(Vec<i32>, Vec<String>)>()?;
            if ids.is_empty() {
                ids = ENTRIES.iter().map(|(id, _)| *id).collect();
            }
            let found = ids.into_iter();
            let found = found.filter_map(|id| Some((id, entry_properties(id)?)));
            (found.collect::<Vec<_>>(),).to_variant()
        }
        "GetProperty" => {
            let (id, name) = params.get::<(i32, String)>()?;
            (entry_properties(id)?.remove(&name)?,).to_variant()
        }
        "Event" => {
            let (id, event, _, _) = params.get::<(i32, String, glib::Variant, u32)>()?;
            choose(id, &event);
            ().to_variant()
        }
        "EventGroup" => {
            let (events,) = params.get::<(Vec<(i32, String, glib::Variant, u32)>,)>()?;
            for (id, event, _, _) in &events {
                choose(*id, event);
            }
            (Vec::<i32>::new(),).to_variant()
        }
        "AboutToShow" => (false,).to_variant(),
        "AboutToShowGroup" => (Vec::<i32>::new(), Vec::<i32>::new()).to_variant(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interfaces_are_well_formed() {
        let node = gio::DBusNodeInfo::for_xml(INTERFACES).unwrap();
        assert!(node.lookup_interface(ITEM).is_some());
        assert!(node.lookup_interface(MENU).is_some());
        // Every property has a value, of the type it is said to have.
        let tray = Tray::default();
        let root = std::env::temp_dir().join(format!("meron-gnome-item-{}", std::process::id()));
        tray.unread.set(2);
        let item = INTERFACES.split("</interface>").next().unwrap();
        let properties = item.lines().filter(|line| line.contains("<property"));
        assert_eq!(properties.clone().count(), 11);
        for line in properties {
            let (name, kind) = (line.split('"').nth(1), line.split('"').nth(3));
            let value = tray.property(name.unwrap(), root.clone());
            assert_eq!(value.unwrap().type_().as_str(), kind.unwrap(), "{line}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_menu_answers_in_its_types() {
        let nobody = Weak::new();
        let ask = |method: &str, params: glib::Variant| menu_answer(&nobody, method, &params);
        let names = Vec::<String>::new();
        let all = ask("GetLayout", (0, -1, names.clone()).to_variant()).unwrap();
        assert_eq!(all.type_().as_str(), "(u(ia{sv}av))");
        assert_eq!(all.child_value(1).child_value(2).n_children(), 6);
        let top = ask("GetLayout", (0, 0, names.clone()).to_variant()).unwrap();
        assert_eq!(top.child_value(1).child_value(2).n_children(), 0);
        assert!(ask("GetLayout", (9, -1, names.clone()).to_variant()).is_none());
        let some = ask("GetGroupProperties", (vec![1, 9], names).to_variant()).unwrap();
        assert_eq!(some.type_().as_str(), "(a(ia{sv}))");
        assert_eq!(some.child_value(0).n_children(), 1);
        let label = ask("GetProperty", (6, "label").to_variant()).unwrap();
        assert_eq!(label.type_().as_str(), "(v)");
    }

    #[test]
    fn a_picture_is_whole() {
        for (unread, monochrome) in [(false, false), (true, false), (false, true), (true, true)] {
            let pictures = pixmap(unread, monochrome);
            let (width, height, pixels) = &pictures[0];
            assert_eq!(pixels.len() as i32, width * height * 4);
            // Transparent in the corner, so the alpha comes first.
            assert_eq!(pixels[0], 0);
        }
    }

    #[test]
    fn the_icon_files_come_back() {
        let root = std::env::temp_dir().join(format!("meron-gnome-tray-{}", std::process::id()));
        let folder = icon_folder(root.clone()).unwrap();
        for (unread, monochrome) in [(false, false), (true, false), (false, true), (true, true)] {
            let name = icon_name(unread, monochrome);
            let there = ["svg", "png"].map(|kind| folder.join(format!("{name}.{kind}")).exists());
            assert!(there.contains(&true), "{name}");
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert!(icon_folder(root.clone()).unwrap().join(ICONS[0].0).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
