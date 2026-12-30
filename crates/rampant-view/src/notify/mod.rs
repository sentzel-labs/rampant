//! Notifications without GPUI: which events become banners, sounds and the
//! Dock count ([`policy`]), and what a banner says ([`content`]).

pub mod content;
pub mod error_label;
pub mod policy;

/// What a notification says. Empty fields are left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub title: String,
    /// A line under the title.
    pub subtitle: String,
    pub body: String,
    /// Notifications with equal threads group together where the system
    /// groups them.
    pub thread: String,
}
