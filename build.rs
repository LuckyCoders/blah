//! Puts the icon into the Windows exe, as resource 1, and names the app for Task Manager.
//! Other systems need nothing here: the Mac app gets its icon in `scripts/build.sh`.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=Resources/Blah.ico");
    // The resource compiler comes with the Windows build tools, so only a build on Windows runs it.
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new().set_icon("Resources/Blah.ico").set("ProductName", "Blah").set("FileDescription", "Blah").compile().expect("the icon compiles into the exe");
    }
}
