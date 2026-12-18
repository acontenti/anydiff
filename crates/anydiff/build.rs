//! Gives the Windows executable its icon and version information.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/anydiff.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/anydiff.ico")
        .set("FileDescription", "anydiff")
        .set("ProductName", "anydiff");
    if let Err(error) = resource.compile() {
        panic!("cannot compile the Windows resource: {error}");
    }
}
