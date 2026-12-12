//! En Windows mete el ícono dentro de reqster.exe, para que se vea en el
//! Explorador y en la barra de tareas. En el resto no hace nada.
fn main() {
    println!("cargo:rerun-if-changed=reqster.rc");
    println!("cargo:rerun-if-changed=assets/icon/reqster.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("reqster.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("no se pudo compilar el ícono de Windows");
    }
}
