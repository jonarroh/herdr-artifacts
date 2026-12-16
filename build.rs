//! Gives the Windows executable its icon (Explorer, Start menu, a pinned
//! taskbar button). The window sets its own while it runs.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico").set("ProductName", "Proyector").set("FileDescription", "Proyector");
        // Only cosmetic: without a resource compiler the build goes on.
        if let Err(error) = resource.compile() {
            println!("cargo:warning=the executable has no icon: {error}");
        }
    }
}
