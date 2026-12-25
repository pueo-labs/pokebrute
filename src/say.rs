//! Messages to the person at the terminal. Standard error can be a file on a
//! full disk or a pipe that nobody reads any more, and the standard macro
//! panics then, which ends the thread that holds a find. This one, in its
//! place in every module below, goes on.

macro_rules! eprintln {
    ($($text:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!(::std::io::stderr().lock(), $($text)*);
    }};
}
