//! Puts the icon into the Windows exe, as resource 1, and names the app for Task Manager.
//! Other systems need nothing here: the Mac app gets its icon in `scripts/build.sh`.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=Resources/Blah.ico");
    // The resource compiler comes with the Windows build tools, so only a build on Windows runs it.
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        // The generic MinGW windres found first on an ARM64 machine can emit an x64 COFF
        // resource. Select the target-prefixed tools so the resource matches the binary.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
            && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64")
        {
            resource
                .set_windres_path("aarch64-w64-mingw32-windres")
                .set_ar_path("aarch64-w64-mingw32-ar");
        }
        resource
            .set_icon("Resources/Blah.ico")
            .set("ProductName", "Blah")
            .set("FileDescription", "Blah")
            .compile()
            .expect("the icon compiles into the exe");
    }
}
