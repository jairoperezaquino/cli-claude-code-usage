//! Panics while the terminal is set up. tests/pty.rs checks that it is put back.
fn main() {
    let _guard = cmux_usage::term::Guard::new().unwrap();
    panic!("on purpose");
}
