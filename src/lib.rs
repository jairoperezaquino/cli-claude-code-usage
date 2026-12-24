//! Claude usage dashboard. `fetch`, `binary` and `term` do the I/O, with `sys` below them; everything
//! else is pure and tested without a terminal.

#![deny(unsafe_code)]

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
#[allow(unsafe_code)]
mod sys;
pub mod term;
pub mod wrap;
