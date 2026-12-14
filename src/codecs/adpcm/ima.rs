//! IMA ADPCM, WAV flavour (the IMA reference algorithm).
//!
//! A block starts with 4 bytes per channel (first sample, step index, zero),
//! followed by groups of 4 bytes (8 samples) that take turns between channels,
//! low nibble first.

use crate::Message;
use crate::message::Result;

const STEPS: [i32; 89] = [
	7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73,
	80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494,
	544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499,
	2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487,
	12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const INDEX_STEPS: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
const MAX_INDEX: u8 = 88;

struct Channel {
	predictor: i32,
	index: u8,
}

impl Channel {
	fn expand(&mut self, nibble: u8) -> i16 {
		let step = STEPS[usize::from(self.index)];
		let mut diff = step >> 3;
		if nibble & 4 != 0 {
			diff += step;
		}
		if nibble & 2 != 0 {
			diff += step >> 1;
		}
		if nibble & 1 != 0 {
			diff += step >> 2;
		}
		if nibble & 8 != 0 {
			diff = -diff;
		}
		self.predictor = (self.predictor + diff).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
		let index = i32::from(self.index) + INDEX_STEPS[usize::from(nibble & 7)];
		self.index = index.clamp(0, i32::from(MAX_INDEX)) as u8;
		self.predictor as i16
	}

	fn compress(&mut self, sample: i16) -> u8 {
		let mut step = STEPS[usize::from(self.index)];
		let mut diff = i32::from(sample) - self.predictor;
		let mut nibble = 0;
		if diff < 0 {
			nibble = 8;
			diff = -diff;
		}
		for bit in [4, 2, 1] {
			if diff >= step {
				nibble |= bit;
				diff -= step;
			}
			step >>= 1;
		}
		// follow the decoder exactly, so that errors do not accumulate
		self.expand(nibble);
		nibble
	}
}

/// Decodes one block to interleaved samples.
pub fn decode_block(block: &[u8], channels: usize) -> Result<Vec<i16>> {
	let header = 4 * channels;
	if channels == 0 || block.len() < header {
		return Err(Message::Codec("adpcm block is too short"));
	}
	let (header, body) = block.split_at(header);

	let mut states = Vec::with_capacity(channels);
	for bytes in header.chunks_exact(4) {
		if bytes[2] > MAX_INDEX {
			return Err(Message::Codec("invalid adpcm step index"));
		}
		let predictor = i32::from(i16::from_le_bytes([bytes[0], bytes[1]]));
		states.push(Channel { predictor, index: bytes[2] });
	}

	let groups = body.len() / (4 * channels);
	let mut samples = vec![0i16; (groups * 8 + 1) * channels];
	for (channel, state) in states.iter().enumerate() {
		samples[channel] = state.predictor as i16;
	}
	for (group, bytes) in body.chunks_exact(4 * channels).enumerate() {
		for (channel, (state, four)) in states.iter_mut().zip(bytes.chunks_exact(4)).enumerate() {
			for (i, byte) in four.iter().enumerate() {
				let at = 1 + group * 8 + i * 2;
				samples[at * channels + channel] = state.expand(byte & 0x0F);
				samples[(at + 1) * channels + channel] = state.expand(byte >> 4);
			}
		}
	}
	Ok(samples)
}

/// Encodes `samples` (interleaved, at least one per channel) into one block.
/// `indices` holds each channel's step index and carries over between blocks.
pub fn encode_block(samples: &[i16], channels: usize, indices: &mut [u8]) -> Vec<u8> {
	let count = samples.len() / channels;
	let groups = count.saturating_sub(1).div_ceil(8);
	let mut block = vec![0u8; 4 * channels * (groups + 1)];

	for channel in 0..channels {
		let sample = |at: usize| samples[at.min(count - 1) * channels + channel];
		let mut state =
			Channel { predictor: i32::from(sample(0)), index: indices[channel].min(MAX_INDEX) };
		block[4 * channel..4 * channel + 2].copy_from_slice(&sample(0).to_le_bytes());
		block[4 * channel + 2] = state.index;

		for group in 0..groups {
			let start = 4 * channels * (group + 1) + 4 * channel;
			for (i, byte) in block[start..start + 4].iter_mut().enumerate() {
				let at = 1 + group * 8 + i * 2;
				let low = state.compress(sample(at));
				*byte = low | (state.compress(sample(at + 1)) << 4);
			}
		}
		indices[channel] = state.index;
	}
	block
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn decodes_like_libsndfile() {
		// stereo, step indices 40 and 70, random nibbles
		let block = [
			46, 251, 40, 0, 48, 117, 70, 0, 184, 144, 148, 176, 242, 4, 4, 107, 55, 91, 143, 162, 150,
			117, 0, 72,
		];
		let expected = [
			-1234, 30000, -1276, 32767, -1543, 22722, -1509, 32767, -1603, 32767, -1345, 32767, -1448,
			32767, -1417, 20607, -1617, 32767, -1226, 32767, -834, 20481, -1191, 32767, -682, 32767,
			-1702, 32767, -1847, 32767, -1185, 29382, -1786, 32767,
		];
		assert_eq!(decode_block(&block, 2).unwrap(), expected);
	}

	#[test]
	fn encoded_blocks_follow_the_signal() {
		let samples: Vec<i16> =
			(0..2 * 1017).map(|i| (8000.0 * (i as f64 / 40.0).sin()) as i16).collect();
		let mut indices = [0, 0];
		// the first block adapts the step size, the second reuses it
		encode_block(&samples, 2, &mut indices);
		let block = encode_block(&samples, 2, &mut indices);
		assert_eq!(block.len(), 1024);

		let decoded = decode_block(&block, 2).unwrap();
		assert_eq!(decoded.len(), samples.len());
		let worst = samples.iter().zip(&decoded).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
		assert!(worst < 500, "worst error {worst}");
	}

	#[test]
	fn rejects_damaged_blocks() {
		assert!(decode_block(&[0; 3], 1).is_err());
		assert!(decode_block(&[0, 0, 89, 0], 1).is_err());
		assert!(decode_block(&[0; 8], 0).is_err());
		// a partial group is ignored
		assert_eq!(decode_block(&[0; 7], 1).unwrap(), [0]);
	}
}
