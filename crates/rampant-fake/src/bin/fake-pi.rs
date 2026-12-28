//! A scripted stand-in for `pi --mode rpc`, for tests. See [`rampant_fake::run`] for how it
//! plays its script and `rampant_fake::pi` for the script format.

fn main() {
    rampant_fake::run::main(&rampant_fake::pi::DIALECT)
}
