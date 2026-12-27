//! The stages of a talk's answer (docs/messages.md, 「The live talk」): storing a part is counted apart from handing
//! it over.

use bmo_receiver::chat::talk_times::Moments;

fn moments(kept_ms: Option<i64>) -> Moments {
  Moments {
    ended: 10_000,
    quiet_ms: Some(1_000),
    hear_ms: Some(100),
    kept_ms,
    entered: Some(11_800),
    called: Some(12_000),
    spoke: 12_500,
    sounded: 13_000,
    ..Moments::default()
  }
}

#[test]
fn storing_is_counted_apart_and_the_wait_for_earlier_parts_goes_with_the_handing_over() {
  let stages = moments(Some(200)).stages();

  assert_eq!((stages.kept_ms, stages.entered_ms), (Some(200), Some(600)));
  assert_eq!((stages.rest_ms, stages.total_ms), (Some(0), 3_000));
}

#[test]
fn a_part_with_no_storing_time_counts_all_of_it_as_handing_over() {
  let stages = moments(None).stages();

  assert_eq!((stages.kept_ms, stages.entered_ms), (None, Some(800)));
  assert_eq!((stages.rest_ms, stages.total_ms), (Some(0), 3_000));
}
