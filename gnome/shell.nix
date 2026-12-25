{ pkgs ? import <nixpkgs> {} }:

# The GNOME frontend: Rust plus the GTK 4, libadwaita and WebKitGTK
# development files. Building meron-core also needs D-Bus for the keyring and
# protoc for Signal's protocol.
pkgs.mkShell {
  packages = with pkgs; [
    cargo
    rustc
    rustfmt
    clippy
    pkg-config
    gtk4
    libadwaita
    webkitgtk_6_0
    dbus
    protobuf
  ];
}
