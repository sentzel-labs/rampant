//! What a tool card's output well shows.

/// What a tool card's output well shows.
pub struct OutputText {
    pub text: String,
    /// It is the start of an output whose rest isn't read.
    pub partial: bool,
}
