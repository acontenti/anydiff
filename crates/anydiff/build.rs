//! Gives the Windows executable its icon, version information and manifest.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/anydiff.ico");
    println!("cargo:rerun-if-changed=anydiff.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/anydiff.ico")
        .set_manifest_file("anydiff.manifest")
        .set("FileDescription", "anydiff")
        .set("ProductName", "anydiff");
    if let Err(error) = resource.compile() {
        panic!("cannot compile the Windows resource: {error}");
    }
}
