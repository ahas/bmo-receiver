//! A seat's sound turned between its two shapes: the websocket's 16-bit samples and the Opus a UDP line carries.

use std::sync::Arc;

use opus_pure::{Application, MAX_PACKET_BYTES, MAX_PACKET_SAMPLES, OpusDecoder, OpusEncoder};

/// The rate the samples decoded off a UDP line are at.
pub(super) const DECODED_RATE: u32 = 24_000;

// Speech at a rate no ear tells from the samples, in packets small enough to lose.
const BITS_PER_SECOND: i32 = 40_000;

/// Whether samples at `rate` can go out as Opus, which takes these rates alone.
pub(crate) fn encodes(rate: u32) -> bool {
  matches!(rate, 8_000 | 12_000 | 16_000 | 24_000 | 48_000)
}

/// One speaker's sound, turned as its listeners need it.
#[derive(Default)]
pub(crate) struct Converter {
  encoder: Option<Encoding>,
  decoder: Option<OpusDecoder>,
}

struct Encoding {
  rate: u32,
  encoder: OpusEncoder,
  // The samples short of a whole frame, which go out with the next.
  left: Vec<i16>,
}

impl Encoding {
  // Ten milliseconds, the shortest frame the browsers send too.
  fn frame(&self) -> usize {
    self.rate as usize / 100
  }

  fn packet(&mut self, samples: &[i16]) -> Option<Arc<[u8]>> {
    let mut packet = [0; MAX_PACKET_BYTES];

    match self.encoder.encode_s16(samples, samples.len(), &mut packet) {
      Ok(length) => Some(Arc::from(&packet[..length])),
      Err(why) => {
        eprintln!("a talk's sound was not encoded: {why}");
        None
      }
    }
  }
}

impl Converter {
  /// The whole frames of Opus the samples complete, none where the rate is one Opus does not take.
  pub(crate) fn encoded(&mut self, rate: u32, samples: &[u8]) -> Vec<Arc<[u8]>> {
    if self.encoder.as_ref().is_none_or(|encoding| encoding.rate != rate) {
      let made = OpusEncoder::new(rate as i32, 1, Application::RestrictedLowDelay);

      self.encoder = match made {
        Ok(mut encoder) => {
          encoder.bitrate_bps = BITS_PER_SECOND;

          Some(Encoding {
            rate,
            encoder,
            left: Vec::new(),
          })
        }
        Err(why) => {
          eprintln!("a talk's sound at {rate} Hz is not encoded: {why}");
          None
        }
      };
    }

    let Some(encoding) = self.encoder.as_mut() else { return Vec::new() };
    let mut held = std::mem::take(&mut encoding.left);

    held.extend(samples.as_chunks::<2>().0.iter().map(|&two| i16::from_le_bytes(two)));

    let mut frames = held.chunks_exact(encoding.frame());
    let packets = frames.by_ref().filter_map(|frame| encoding.packet(frame)).collect();

    encoding.left = frames.remainder().to_vec();

    packets
  }

  /// The last frame of a line, its missing end silent; none where no samples wait.
  pub(super) fn rest(&mut self) -> Option<Arc<[u8]>> {
    let encoding = self.encoder.as_mut()?;
    let mut left = std::mem::take(&mut encoding.left);

    if left.is_empty() {
      return None;
    }

    left.resize(encoding.frame(), 0);
    encoding.packet(&left)
  }

  /// The samples of a packet off a UDP line, mono at `DECODED_RATE`, each two bytes little-endian.
  pub(super) fn decoded(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
    if self.decoder.is_none() {
      self.decoder = OpusDecoder::new(DECODED_RATE as i32, 1).ok();
    }

    let mut samples = vec![0; MAX_PACKET_SAMPLES];

    match self.decoder.as_mut()?.decode_s16(packet, MAX_PACKET_SAMPLES, &mut samples) {
      Ok(length) => Some(samples[..length].iter().flat_map(|one| one.to_le_bytes()).collect()),
      Err(why) => {
        eprintln!("a talk's sound was not decoded: {why}");
        None
      }
    }
  }
}
