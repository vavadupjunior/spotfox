fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("compiling the Slint UI");

    // Windows: the fox icon in Explorer, the taskbar and Alt+Tab, and the
    // product name in the file's properties.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/spotfox.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/spotfox.ico")
            .set("ProductName", "Spotfox")
            .set("FileDescription", "Spotfox")
            .set("LegalCopyright", "GPL-3.0-only");
        res.compile().expect("embedding the Windows icon");
    }
}
