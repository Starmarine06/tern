//! Builds Tern's icon and name into the program, for Start, search and Explorer.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/tern.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/tern.ico")
        .set("ProductName", "Tern")
        .set("FileDescription", "Tern dock");
    resource.compile().expect("the icon could not be built in");
}
