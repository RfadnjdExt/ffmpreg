//! Microsoft ADPCM.
//!
//! A block starts with a predictor number per channel, then each channel's step
//! size, second sample and first sample. The nibbles that follow are stored high
//! first and take turns between channels.

use crate::Message;
use crate::message::Result;

/// The seven predictors every MS ADPCM file declares.
pub const COEFFICIENTS: [(i16, i16); 7] =
	[(256, 0), (512, -256), (0, 0), (192, 64), (240, 0), (460, -208), (392, -232)];
const ADAPTATION: [i64; 16] =
	[230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230];
const MIN_DELTA: i64 = 16;
/// Keeps `delta * ADAPTATION` small on damaged input.
const MAX_DELTA: i64 = i32::MAX as i64 / 768;

#[derive(Clone, Copy)]
struct Channel {
	coefficients: (i16, i16),
	delta: i64,
	/// The last sample, then the one before it.
	history: (i16, i16),
}

impl Channel {
	fn predict(&self) -> i64 {
		let (c1, c2) = self.coefficients;
		let (s1, s2) = self.history;
		(i64::from(s1) * i64::from(c1) + i64::from(s2) * i64::from(c2)) / 256
	}

	fn expand(&mut self, nibble: u8) -> i16 {
		let signed = i64::from(nibble) - if nibble >= 8 { 16 } else { 0 };
		let sample =
			(self.predict() + signed * self.delta).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
		self.history = (sample, self.history.0);
		self.delta = (ADAPTATION[usize::from(nibble)] * self.delta / 256).clamp(MIN_DELTA, MAX_DELTA);
		sample
	}

	fn compress(&mut self, sample: i16) -> u8 {
		let error = i64::from(sample) - self.predict();
		let half = self.delta / 2 * error.signum();
		let nibble = ((error + half) / self.delta.max(1)).clamp(-8, 7);
		let nibble = (nibble & 0x0F) as u8;
		self.expand(nibble);
		nibble
	}
}

/// Decodes one block to interleaved samples.
pub fn decode_block(block: &[u8], channels: usize) -> Result<Vec<i16>> {
	let header = 7 * channels;
	if !(1..=2).contains(&channels) || block.len() < header {
		return Err(Message::Codec("adpcm block is too short"));
	}
	let word = |at: usize| i16::from_le_bytes([block[at], block[at + 1]]);

	let mut states = Vec::with_capacity(channels);
	for (channel, &predictor) in block.iter().take(channels).enumerate() {
		let coefficients =
			*COEFFICIENTS.get(usize::from(predictor)).ok_or(Message::Codec("invalid adpcm predictor"))?;
		states.push(Channel {
			coefficients,
			delta: i64::from(word(channels + 2 * channel)),
			history: (word(3 * channels + 2 * channel), word(5 * channels + 2 * channel)),
		});
	}

	let body = &block[header..];
	let total = (2 + body.len() * 2 / channels) * channels;
	let mut samples = Vec::with_capacity(total + 1);
	samples.extend(states.iter().map(|s| s.history.1));
	samples.extend(states.iter().map(|s| s.history.0));
	for (i, nibble) in body.iter().flat_map(|b| [b >> 4, b & 0x0F]).enumerate() {
		samples.push(states[i % channels].expand(nibble));
	}
	samples.truncate(total);
	Ok(samples)
}

/// Encodes `samples` (interleaved, at least one per channel) into one block of
/// `count` samples per channel, repeating silence past the end of `samples`.
pub fn encode_block(samples: &[i16], channels: usize, count: usize) -> Vec<u8> {
	let coded = count.saturating_sub(2);
	let mut block = vec![0u8; 7 * channels + (coded * channels).div_ceil(2)];

	let mut headers = Vec::with_capacity(channels);
	for channel in 0..channels {
		let sample = |at: usize| samples.get(at * channels + channel).copied().unwrap_or(0);

		// try every predictor and keep the one with the smallest error
		let mut best: Option<(u64, usize, Channel, Vec<u8>)> = None;
		for (number, &coefficients) in COEFFICIENTS.iter().enumerate() {
			let start = initial_state(coefficients, &sample, count);
			let mut state = start;
			let mut total = 0u64;
			let mut nibbles = Vec::with_capacity(coded);
			for at in 2..count {
				nibbles.push(state.compress(sample(at)));
				let error = u64::from(sample(at).abs_diff(state.history.0));
				total = total.saturating_add(error * error);
			}
			if best.as_ref().is_none_or(|b| total < b.0) {
				best = Some((total, number, start, nibbles));
			}
		}
		let Some((_, number, start, nibbles)) = best else { continue };

		for (i, nibble) in nibbles.into_iter().enumerate() {
			let index = i * channels + channel;
			let shift = if index.is_multiple_of(2) { 4 } else { 0 };
			block[7 * channels + index / 2] |= nibble << shift;
		}
		headers.push((number as u8, start));
	}

	// predictor numbers, then each header field for all channels
	for (channel, (number, start)) in headers.into_iter().enumerate() {
		block[channel] = number;
		for (field, value) in [
			(channels, start.delta as i16),
			(3 * channels, start.history.0),
			(5 * channels, start.history.1),
		] {
			let at = field + 2 * channel;
			block[at..at + 2].copy_from_slice(&value.to_le_bytes());
		}
	}
	block
}

/// The header state: the first two samples, and a step size guessed from how
/// far the predictor is off over the next few.
fn initial_state(
	coefficients: (i16, i16),
	sample: &impl Fn(usize) -> i16,
	count: usize,
) -> Channel {
	let mut probe = Channel { coefficients, delta: MIN_DELTA, history: (sample(1), sample(0)) };
	let (mut sum, mut seen) = (0i64, 0i64);
	for at in 2..count.min(10) {
		sum += (i64::from(sample(at)) - probe.predict()).abs();
		seen += 1;
		probe.history = (sample(at), probe.history.0);
	}
	let delta = (sum / seen.max(1) / 4).clamp(MIN_DELTA, i64::from(i16::MAX));
	Channel { coefficients, delta, history: (sample(1), sample(0)) }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn decodes_like_ffmpeg() {
		// stereo with predictors 6 and 5, which have negative coefficients
		let block = [
			6, 5, 188, 2, 132, 3, 224, 177, 152, 58, 200, 181, 176, 54, 94, 253, 24, 5, 234, 202, 130,
			121,
		];
		let expected = [
			-19000, 14000, -20000, 15000, -9906, 13778, 1838, 10145, 12795, 1234, 17926, 4850, 14233,
			-13132, 2640, -32768, -15824, -20418, -8332, -32768,
		];
		assert_eq!(decode_block(&block, 2).unwrap(), expected);
	}

	#[test]
	fn encoded_blocks_follow_the_signal() {
		let samples: Vec<i16> =
			(0..2 * 1012).map(|i| (8000.0 * (i as f64 / 40.0).sin()) as i16).collect();
		let block = encode_block(&samples, 2, 1012);
		assert_eq!(block.len(), 1024);

		let decoded = decode_block(&block, 2).unwrap();
		assert_eq!(decoded.len(), samples.len());
		let worst = samples.iter().zip(&decoded).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
		assert!(worst < 500, "worst error {worst}");
	}

	#[test]
	fn rejects_damaged_blocks() {
		assert!(decode_block(&[0; 6], 1).is_err());
		assert!(decode_block(&[7, 16, 0, 0, 0, 0, 0], 1).is_err());
		assert!(decode_block(&[0; 21], 3).is_err());
		// absurd step sizes must not overflow
		let mut block = vec![0xFF; 64];
		block[0] = 1;
		block[1..3].copy_from_slice(&i16::MAX.to_le_bytes());
		assert!(decode_block(&block, 1).is_ok());
	}
}
