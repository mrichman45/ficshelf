fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // Inside another program (feature "embedded") that program brings its
    // own icon and version resource; a second one would not link.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && std::env::var_os("CARGO_FEATURE_EMBEDDED").is_none() {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico").set("ProductName", "Pagewright").set("FileDescription", "Pagewright PDF editor");
        if let Err(e) = r.compile() {
            println!("cargo:warning=no Windows icon: {e}");
        }
    }
}
