//! Bettet Icon und Versionsinfos in die Windows-EXE ein
//! (sichtbar im Explorer, in der Taskleiste und unter Eigenschaften → Details).

fn main() {
    println!("cargo:rerun-if-changed=assets/ferrofiles.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/ferrofiles.ico")
        .set("ProductName", "FerroFiles")
        .set("FileDescription", "FerroFiles – schneller Dateimanager")
        .set("InternalName", "FerroFiles")
        .set("OriginalFilename", "FerroFiles.exe")
        .set("LegalCopyright", "MIT-Lizenz");
    if let Err(e) = res.compile() {
        // Ohne Resource-Compiler trotzdem bauen – nur eben ohne EXE-Icon.
        println!("cargo:warning=Icon konnte nicht eingebettet werden: {e}");
    }
}
