fn main() {
    rampant_build::embed_windows_icon(&["rampant"]);
    // Debug builds of the CLI can exhaust the default MSVC main stack
    // when dispatching control requests with large protocol messages.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=rampant=/STACK:8388608");
    }
}
