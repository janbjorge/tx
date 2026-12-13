//! Coverage-guided target for the parser, on raw bytes.
//!
//! The proptest generators build text from the grammar. This target takes
//! any bytes, so it also reaches a carriage return, a tab, a byte order
//! mark and invalid UTF-8. Under `cargo test` it replays the seed files and
//! random inputs. Under `just fuzz-cover` libFuzzer steers the inputs.

use super::verbs;
use crate::{parse, render_rejection};

fn check_bytes(bytes: &[u8]) {
    let source = String::from_utf8_lossy(bytes);
    let first = match parse(&source) {
        Ok(first) => first,
        Err(failure) => {
            assert_ne!(failure.errors.len(), 0);
            assert_ne!(render_rejection(&failure.errors), "");
            return;
        }
    };
    let printed = first.to_string();
    let second = parse(&printed).expect("the canonical print parses");
    assert_eq!(second.to_string(), printed);
    assert_eq!(verbs(&second), verbs(&first));
    assert_eq!(parse(&second.to_string()), Ok(second));
}

#[test]
fn parse_bytes() {
    bolero::check!().for_each(check_bytes);
}
