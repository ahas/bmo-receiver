//! A live talk's voice over UDP (`crate::sound_udp`): the listener's offer answered, and one line at a time of
//! the room's speeches sent over the connection as the voice engine makes it, told as it goes by one JSON object
//! a line: `{began}` and `{ended}`, the RTP times of its first sample and of the one past its last, or `{lost}`
//! where it cannot be heard out that way.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::chat::voice_faults::{self, Faulted, Gap};
use crate::group_talk::codec::{self, Converter};
use crate::group_talk::voice::{self, Frames};
use crate::receiver::Receiver;
use crate::sound_udp::{Heard, Link, Owner, Reach};

// The RTP clock of Opus, in ticks a millisecond.
const TICKS_PER_MS: u64 = 48;

/// The connection a talk's listener made, held as long as the talk is.
pub struct Connection {
  link: Link,
  // The line of the connection the listener receives on.
  line: usize,
  connected: watch::Receiver<bool>,
  born: Instant,
  // The RTP time past the last sample sent.
  end: AtomicU64,
  // Moves as each line is asked, which stops the one before.
  turn: watch::Sender<u64>,
}

impl Connection {
  fn hears(&self) -> bool {
    let past = Duration::from_millis(CHAT_ROUND.group_lane.udp_heard_ms);

    *self.connected.borrow() && self.link.heard_within(past)
  }

  // Where a line that starts now stands on the clock, which never goes back.
  fn starts(&self) -> u64 {
    let now = self.born.elapsed().as_millis() as u64 * TICKS_PER_MS;

    now.max(self.end.load(Ordering::Relaxed))
  }
}

/// The offer of the listener of `talk` answered, with the connection to hold for it; none where no road stands or
/// the offer has no line to send on.
pub async fn accept(receiver: &Receiver, talk: &str, sdp: &str) -> Option<(String, Connection)> {
  let owner = Owner {
    talk: talk.to_owned(),
    seat: "listener".to_owned(),
    server: false,
  };
  let accepted = match receiver.sound_udp()?.accept(owner, Reach::Member, sdp).await {
    Ok(accepted) => accepted,
    Err(why) => {
      eprintln!("talk {talk} is not heard over UDP: {why}");
      return None;
    }
  };
  let line = *accepted.receiving.first()?;
  let (up, connected) = watch::channel(false);
  let mut heard = accepted.heard;

  tokio::spawn(async move {
    while let Some(heard) = heard.recv().await {
      // What the listener sends only shows that it is there.
      if matches!(heard, Heard::Connected) {
        let _ = up.send(true);
      }
    }
  });

  let road = Connection {
    link: accepted.link,
    line,
    connected,
    born: Instant::now(),
    end: AtomicU64::new(0),
    turn: watch::Sender::new(0),
  };

  Some((accepted.answer, road))
}

// The line cannot be heard out over the connection.
struct Lost;

fn tell(out: &mpsc::UnboundedSender<String>, word: &Value) {
  let _ = out.send(format!("{word}\n"));
}

fn lost(out: &mpsc::UnboundedSender<String>) {
  tell(out, &json!({ "lost": true }));
}

/// A line of the talk `talk` to be sent: the speech `briefing` of the room, voicing the message `message` where
/// one is named, from its `from`th second.
pub struct Said {
  pub room: i64,
  pub talk: String,
  pub briefing: i64,
  pub message: Option<i64>,
  pub from: f64,
}

/// The speech of `line` sent over `road`, and what becomes of it. Dropping what is
/// answered stops the sound, as a later line of the talk does, which ends this one with nothing more said.
pub fn send(
  receiver: Receiver,
  line: Said,
  road: Option<Arc<Connection>>,
) -> mpsc::UnboundedReceiver<String> {
  let (out, told) = mpsc::unbounded_channel();
  let Some(road) = road.filter(|road| road.hears()) else {
    lost(&out);
    return told;
  };

  let mut turn = road.turn.subscribe();
  let mut mine = 0;

  road.turn.send_modify(|turn| {
    *turn += 1;
    mine = *turn;
  });
  let mut connected = road.connected.clone();
  let road = Arc::downgrade(&road);

  tokio::spawn(async move {
    tokio::select! {
      biased;
      () = out.closed() => {}
      // Its sender goes with the connection, so an error here is a connection let go.
      replaced = turn.wait_for(|now| *now != mine) => if replaced.is_err() {
        lost(&out);
      },
      _ = connected.wait_for(|up| !up) => lost(&out),
      said = say(&receiver, &line, &road, &out) => match said {
        Ok(end) => tell(&out, &json!({ "ended": end as u32 })),
        Err(Lost) => lost(&out),
      },
    }
  });

  told
}

// The speech written to the connection at the pace it is said, answered with the RTP time past its last sample.
async fn say(
  receiver: &Receiver,
  line: &Said,
  road: &Weak<Connection>,
  out: &mpsc::UnboundedSender<String>,
) -> Result<u64, Lost> {
  let lane = &CHAT_ROUND.live_lane;
  let speech = voice::coming(receiver, line.room, line.briefing).await.ok_or(Lost)?;
  let mut frames = Frames::new(line.room, speech, line.from, lane.line_gather_ms, lane.line_lead_ms);
  let mut converter = Converter::default();
  let mut end = None;

  while frames.gathered().await {
    if let Some(gap) = frames.take_dry() {
      keep_dry(receiver, line, gap);
    }

    let (rate, mut samples) = frames.frame(receiver.sound_pace()).await;

    if !codec::encodes(rate) {
      return Err(Lost);
    }

    // Ten milliseconds whole, the last of the speech filled with silence.
    samples.resize(rate as usize / 100, 0);

    let bytes: Vec<u8> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
    let road = road.upgrade().filter(|road| road.hears()).ok_or(Lost)?;

    for opus in converter.encoded(rate, &bytes) {
      // Within a line the clock counts its samples alone, so a listener reads its place in the line off it.
      let at = end.unwrap_or_else(|| road.starts());
      let next = at + 10 * TICKS_PER_MS;

      road.link.write(road.line, at, opus);
      road.end.store(next, Ordering::Relaxed);

      if end.replace(next).is_none() {
        tell(out, &json!({ "began": at as u32 }));
      }
    }
  }

  if frames.cut() {
    return Err(Lost);
  }

  end.or_else(|| road.upgrade().map(|road| road.starts())).ok_or(Lost)
}

// The gap kept in the talk's traces, apart from the sound so nothing waits on it.
fn keep_dry(receiver: &Receiver, line: &Said, gap: Gap) {
  let receiver = receiver.clone();
  let (room, talk, message, briefing) = (line.room, line.talk.clone(), line.message, line.briefing);

  tokio::spawn(async move {
    let fault = Faulted {
      room,
      talk: &talk,
      message,
      briefing: Some(briefing),
      code: "dry",
      gap: Some(gap),
    };

    if let Err(why) = voice_faults::keep(&receiver, fault).await {
      eprintln!("chat {room}: a gap in a line's sound was not kept: {}", why.detail);
    }
  });
}
