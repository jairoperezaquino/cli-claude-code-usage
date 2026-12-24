//! Claude usage dashboard. `fetch` and `term` do the I/O; everything else is pure and tested
//! without a terminal.

pub mod binary;
pub mod clock;
pub mod fetch;
pub mod input;
pub mod parse;
pub mod render;
pub mod reset;
pub mod schedule;
pub mod screen;
pub mod state;
pub mod style;
pub mod term;
pub mod wrap;
