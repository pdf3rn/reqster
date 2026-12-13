//! On Windows, embeds the icon in reqster.exe so it shows in Explorer and
//! on the taskbar. Does nothing elsewhere.
fn main() {
    println!("cargo:rerun-if-changed=reqster.rc");
    println!("cargo:rerun-if-changed=assets/icon/reqster.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("reqster.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("could not compile the Windows icon");
    }
}
