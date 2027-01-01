//! Avatars in the colors Meron gives them, where libadwaita picks others for
//! the same names, a gray among them.

use adw::prelude::*;
use gtk::glib;

/// How many colors there are (see `.tint-0` and on in style.rs).
const TINTS: u64 = 8;

/// The color of a name, by the same hash as Meron's `avatarColor`.
fn tint(name: &str) -> u64 {
    // As JavaScript counts: only the shift wraps around at 32 bits.
    let hash = name.encode_utf16().fold(0i64, |hash, unit| {
        i64::from(unit) + i64::from((hash as i32) << 5) - hash
    });
    hash.unsigned_abs() % TINTS
}

/// The initials of a name, as Meron's `initials` takes them: of its first two
/// words, an address being two. A space apart, as libadwaita, which takes those
/// of the first and last word, then shows them both.
fn initials(name: &str) -> String {
    // An accent written apart belongs to its letter.
    let name = glib::normalize(name, glib::NormalizeMode::DefaultCompose);
    let words = name.split(|c: char| c.is_whitespace() || c == '@');
    let letters = words.filter_map(|word| word.chars().next()).take(2);
    letters.map(String::from).collect::<Vec<_>>().join(" ")
}

/// An avatar with the initials and color of `name`.
pub fn new(size: i32, name: Option<&str>, show_initials: bool) -> adw::Avatar {
    let avatar = adw::Avatar::new(size, None, show_initials);
    set_name(&avatar, name.unwrap_or_default());
    avatar
}

/// Give an avatar the initials and color of `name`. For a new name only: each
/// is kept as long as the avatar.
pub fn set_name(avatar: &adw::Avatar, name: &str) {
    avatar.set_text(Some(&initials(name)));
    // libadwaita reads out the text, which is only letters now, and may do so
    // again with each picture.
    read_out(avatar, name);
    let name_read = name.to_string();
    avatar.connect_custom_image_notify(move |avatar| read_out(avatar, &name_read));
    let now = tint(name);
    for one in 0..TINTS {
        let class = format!("tint-{one}");
        if one == now {
            avatar.add_css_class(&class);
        } else {
            avatar.remove_css_class(&class);
        }
    }
}

fn read_out(avatar: &adw::Avatar, name: &str) {
    avatar
        .upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Label(name)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_the_colors_meron_gives_them() {
        // What Meron's avatarColor picks.
        for (name, color) in EXPECTED {
            assert_eq!(tint(name), color, "{name}");
        }
    }

    #[test]
    fn names_have_the_initials_meron_gives_them() {
        for (name, letters) in [
            ("", ""),
            ("info", "i"),
            ("info@example.com", "i e"),
            ("Ping Chen", "P C"),
            (" Anna  van Dijk", "A v"),
            ("受信トレイ", "受"),
            ("E\u{301}mile", "É"),
        ] {
            assert_eq!(initials(name), letters, "{name}");
        }
    }

    const EXPECTED: [(&str, u64); 5] = [
        ("", 0),
        ("Ping Chen", 4),
        ("GitHub", 5),
        ("受信トレイ", 2),
        ("notifications@github.com with a rather long name", 2),
    ];
}
