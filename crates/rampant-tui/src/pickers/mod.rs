//! The pickers: a query over a list, opened over everything.
//!
//! - [`list`]: [`list::FuzzyList`], the widget each is made of, for any
//!   view that needs a filtered list (see its docs), and [`input`], its
//!   query line.
pub mod files;
pub mod history;
pub mod input;
pub mod list;
pub mod open_project;
pub mod path;
pub mod project;
pub mod root;
#[cfg(test)]
pub(crate) mod testing;
pub mod text;
pub mod viewer;
pub mod window;
