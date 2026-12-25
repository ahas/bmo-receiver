//! The words' form on their way out: which addresses keep their dashes.

use bmo_receiver::form::outgoing;

#[test]
fn a_halfwidth_hangul_letter_ends_an_address() {
  let letter = char::from_u32(0xffa1).expect("a letter");

  assert_eq!(
    outgoing(&format!("https://example.com/a{letter}x\u{2014}y")),
    format!("https://example.com/a{letter}x: y")
  );
}
