use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=MERON_DIR");
    let root = env::var_os("MERON_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../../meron"))
        .canonicalize()
        .expect("Check out meron next to meron-lab or set MERON_DIR to its absolute path");
    println!("cargo:rustc-env=MERON_DIR={}", root.display());

    glib_build_tools::compile_resources(
        &[root.join("metadata/flatpak"), PathBuf::from("data/icons")],
        "data/meron.gresource.xml",
        "meron.gresource",
    );
    glib_build_tools::compile_resources(
        &[root.join("desktop/frontend/src/assets/wallpapers")],
        "data/wallpapers.gresource.xml",
        "wallpapers.gresource",
    );
}
