//! The spreadsheet itself: values, formulas, and edits. Nothing here knows about the UI.

pub mod align;
pub mod append;
pub mod chart;
pub mod check;
pub mod clean;
pub mod date;
pub mod delimited;
pub mod eval;
pub mod filter;
pub mod functions;
pub mod health;
pub mod highlight;
pub mod import;
pub mod merge;
pub mod parse;
pub mod paste;
pub mod refs;
pub mod scenario;
pub mod sheet;
pub mod summarize;
pub mod tailwind;
pub mod value;
pub mod why;
pub mod xlsx;

#[cfg(test)]
mod tests;

pub use refs::{Link, Pos, Rect, Splice, col_name};
pub use sheet::{Calc, Cell, HAlign, Results, Sheet, Style, Tint};
pub use value::{Format, Value};
