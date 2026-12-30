//! The colour of a usage limit; what it says is in
//! [`rampant_view::sidebar::limit`].

use gpui::Rgba;

pub(crate) use rampant_view::sidebar::limit::Limit;

use crate::style;

/// The colour a limit is said in: the user's to act on, else waited out.
pub(crate) fn color(limit: &Limit) -> Rgba {
    match limit.needs_you {
        true => style::wait(),
        false => style::soft(),
    }
}
