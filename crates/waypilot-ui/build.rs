fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    pkg_config::Config::new()
        .atleast_version("1.0")
        .probe("gtk4-layer-shell-0")
        .expect("gtk4-layer-shell-0 development library is required on Wayland");
    pkg_config::Config::new()
        .probe("pangocairo")
        .expect("pangocairo development library is required");
}
