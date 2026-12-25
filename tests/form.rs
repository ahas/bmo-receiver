//! The words' form on their way out: which addresses keep their dashes.

use bmo_receiver::form::outgoing;

#[test]
fn a_halfwidth_hangul_letter_ends_an_address() {
  assert_eq!(outgoing("https://example.com/a\u{ffa1}x\u{2014}y"), "https://example.com/a\u{ffa1}x: y");
}
