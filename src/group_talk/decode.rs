//! A voice's sound, OGG/Opus or WAV, read as it comes into 16-bit mono samples.

use std::io::{Cursor, Read};

use opus_pure::{MAX_PACKET_SAMPLES, OggOpusReader, Trim};

const OPUS_RATE: i32 = 24_000;
// A WAV's head ends where its samples begin, well inside this.
const WAV_HEAD_MOST: usize = 4096;

/// The samples of `source`, of the media type `kind`, handed to `sink` with their rate until it answers false.
pub fn decode(
  kind: &str,
  source: impl Read,
  sink: impl FnMut(u32, Vec<i16>) -> bool,
) -> Result<(), String> {
  if kind.contains("wav") { wav(source, sink) } else { opus(source, sink) }
}

fn opus(source: impl Read, mut sink: impl FnMut(u32, Vec<i16>) -> bool) -> Result<(), String> {
  let told = |why: opus_pure::Error| format!("the OGG/Opus sound was not read: {why}");
  let mut reader = OggOpusReader::new(source).map_err(told)?;
  let mut decoder = reader.head().decoder(OPUS_RATE).map_err(told)?;
  let channels = usize::from(reader.head().channel_count.min(2));
  let mut trim = Trim::new(reader.head(), OPUS_RATE, channels).map_err(told)?;
  let mut pcm = vec![0_i16; MAX_PACKET_SAMPLES * channels];

  while let Some(packet) = reader.read_packet().map_err(told)? {
    let samples = decoder.decode_s16(&packet.data, MAX_PACKET_SAMPLES, &mut pcm).map_err(told)?;
    let kept = trim.keep(&packet, &pcm[..samples * channels]);

    if !kept.is_empty() && !sink(OPUS_RATE as u32, mono(kept, channels)) {
      break;
    }
  }

  Ok(())
}

fn mono(samples: &[i16], channels: usize) -> Vec<i16> {
  samples
    .chunks_exact(channels)
    .map(|frame| (frame.iter().map(|&one| i32::from(one)).sum::<i32>() / channels as i32) as i16)
    .collect()
}

// A WAV still being made states no true length, so its head is read with the length of its samples left out.
fn wav(mut source: impl Read, mut sink: impl FnMut(u32, Vec<i16>) -> bool) -> Result<(), String> {
  let unread = |why: std::io::Error| format!("the WAV sound was not read: {why}");
  let mut head = Vec::new();
  let mut piece = [0_u8; 8192];
  let begins = loop {
    if let Some(at) = head.windows(4).position(|four| four == b"data")
      && head.len() >= at + 8
    {
      break at + 8;
    }

    let read = source.read(&mut piece).map_err(unread)?;

    if read == 0 || head.len() > WAV_HEAD_MOST {
      return Err("the WAV sound has no samples".to_owned());
    }

    head.extend_from_slice(&piece[..read]);
  };
  let mut rest = head.split_off(begins);

  head[begins - 4..].fill(0);

  let spec = hound::WavReader::new(Cursor::new(head))
    .map_err(|why| format!("the WAV sound's head was not read: {why}"))?
    .spec();

  if spec.bits_per_sample != 16 || spec.channels == 0 {
    return Err("the WAV sound is not of 16-bit samples".to_owned());
  }

  let channels = usize::from(spec.channels);

  loop {
    let whole = rest.len() - rest.len() % (2 * channels);

    if whole > 0 {
      let samples: Vec<i16> =
        rest[..whole].as_chunks::<2>().0.iter().map(|&two| i16::from_le_bytes(two)).collect();

      rest.drain(..whole);

      if !sink(spec.sample_rate, mono(&samples, channels)) {
        return Ok(());
      }
    }

    let read = source.read(&mut piece).map_err(unread)?;

    if read == 0 {
      return Ok(());
    }

    rest.extend_from_slice(&piece[..read]);
  }
}
