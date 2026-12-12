fn main() {
    slint_build::compile("ui/app.slint").expect("failed to compile ui/app.slint");

    // file icon and version info for glass-todo.exe
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Glass Todo");
        res.set("FileDescription", "Glass Todo");
        res.compile().expect("failed to embed the icon");
    }
}
