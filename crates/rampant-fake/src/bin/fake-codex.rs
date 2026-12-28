//! A scripted stand-in for `codex app-server`, for tests. See [`rampant_fake::run`] for how it
//! plays its script and `rampant_fake::codex` for the script format.

fn main() {
    rampant_fake::run::main(&rampant_fake::codex::DIALECT)
}
