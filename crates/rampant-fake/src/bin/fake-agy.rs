//! A scripted stand-in for `agy acp`, for tests. See [`rampant_fake::run`] for how it
//! plays its script and `rampant_fake::agy` for the script format.

fn main() {
    rampant_fake::run::main(&rampant_fake::agy::DIALECT)
}
