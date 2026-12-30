//! The owner's words read against a job question's options (docs/bmo-window.md): a bare number, with or
//! without the suffix a pack allows, or a piece of text standing in exactly one option.

use bmo_receiver::receiver::wake::question::chosen_option;

use crate::integration::common::units::words;

fn chosen(said: &str) -> Option<i64> {
  chosen_option(said, &options(), &words().commands.option_suffixes)
}

fn options() -> Vec<String> {
  ["moved to rust", "left on bun", "both stood"].map(str::to_owned).to_vec()
}

#[test]
fn a_number_or_a_piece_of_one_option_chooses_it() {
  assert_eq!(chosen("2"), Some(1));
  let third = format!("3{}", words().commands.option_suffixes[0]);

  assert_eq!(chosen(&third), Some(2));
  assert_eq!(chosen("rust"), Some(0));
}

#[test]
fn anything_else_chooses_nothing() {
  assert_eq!(chosen("4"), None);
  assert_eq!(chosen("02"), None);
  assert_eq!(chosen("o"), None);
  assert_eq!(chosen("1\n2"), None);
  assert_eq!(chosen("  "), None);
}
