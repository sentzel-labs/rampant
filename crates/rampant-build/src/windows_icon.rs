use std::path::Path;

/// The artwork's directory: `rampant.rc` declares `rampant.ico` as icon
/// resource 1, the icon Windows shows for the executable.
const ICON_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icon");

/// Links the Rampant icon into the crate's binaries `bins` when the build
/// script targets Windows, so Explorer, shortcuts, the taskbar and the
/// window title bar show it. Call it from a build script. A release build
/// (`RAMPANT_RELEASE=1`) fails without a resource compiler: `rc.exe` from
/// the Windows SDK, or `llvm-rc` or `windres` when cross-compiling; other
/// builds go without the icon.
pub fn embed_windows_icon(bins: &[&str]) {
    let dir = Path::new(ICON_DIR);
    let rc = dir.join("rampant.rc");
    println!("cargo:rerun-if-changed={}", rc.display());
    println!(
        "cargo:rerun-if-changed={}",
        dir.join("rampant.ico").display()
    );
    println!("cargo:rerun-if-env-changed=RAMPANT_RELEASE");
    let result = embed_resource::compile_for(&rc, bins, embed_resource::ParamsIncludeDirs([dir]));
    let result = if std::env::var("RAMPANT_RELEASE").as_deref() == Ok("1") {
        result.manifest_required()
    } else {
        result.manifest_optional()
    };
    if let Err(err) = result {
        panic!("embedding the Windows icon: {err}");
    }
}
