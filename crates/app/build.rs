fn main() {
    println!("cargo:rerun-if-changed=assets/Keymaster.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/Keymaster.ico")
            .set("ProductName", "Keymaster")
            .set("FileDescription", "Keymaster")
            .set("CompanyName", "TechSavageWorks")
            .set("OriginalFilename", "Keymaster.exe");
        r.compile().expect("Windows resources");
    }
}
