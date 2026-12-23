//! Coverage-guided target for the parser, on raw bytes.
//!
//! The proptest generators build text from the grammar. This target takes
//! any bytes, so it also reaches a carriage return, a tab, a byte order
//! mark and invalid UTF-8. Under `cargo test` it replays the seed files and
//! random inputs. Under `just fuzz-cover` libFuzzer steers the inputs.

use super::unnumbered;
use crate::{parse, print_calls, render_rejection};

fn check_bytes(bytes: &[u8]) {
    let source = String::from_utf8_lossy(bytes);
    let first = match parse(&source) {
        Ok(first) => first,
        Err(error) => {
            assert_ne!(render_rejection(&[error]), "");
            return;
        }
    };
    let printed = print_calls(&first);
    let second = parse(&printed).expect("the canonical print parses");
    assert_eq!(print_calls(&second), printed);
    assert_eq!(unnumbered(second), unnumbered(first));
}

#[test]
fn parse_bytes() {
    bolero::check!().for_each(check_bytes);
}
