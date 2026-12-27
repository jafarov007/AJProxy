//! Every page looks as it was approved, see `pages.rs`.

// Windows ignores the time zone that the test asks for.
#![cfg(unix)]

use crate::testing::pages;

#[test]
#[ignore = "a scenario"]
fn light() {
    pages::compare(false);
}

#[test]
#[ignore = "a scenario"]
fn dark() {
    pages::compare(true);
}
