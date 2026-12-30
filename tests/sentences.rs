//! The sentences an answer is cut into, with quotations set aside.

use bmo_receiver::chat::sentences::own_sentences;

#[test]
fn sentences_end_after_their_marks_and_quotations_are_set_aside() {
  assert_eq!(own_sentences("One. Two!\nThree", ""), vec!["One.", " Two!", "\n", "Three"]);
  assert_eq!(own_sentences("said `code` and \"quoted\" here", ""), vec!["said   and   here"]);
  assert_eq!(own_sentences("it's 'quoted' x", ""), vec!["it quoted' x"]);
}

#[test]
fn a_sentence_also_ends_at_white_space_after_a_closing_syllable_given() {
  assert_eq!(own_sentences("ab cd", "b"), vec!["ab", "cd"]);
  assert_eq!(own_sentences("ab cd", ""), vec!["ab cd"]);
}
