//! ITU-T G.711 A-law and mu-law companding (16-bit linear <-> 8-bit code).

use std::sync::OnceLock;

const MULAW_BIAS: i32 = 0x84;

pub fn mulaw_decode(code: u8) -> i16 {
	let code = !code;
	let exponent = u32::from((code >> 4) & 0x07);
	let mantissa = i32::from(code & 0x0F);
	let magnitude = (((mantissa << 3) + MULAW_BIAS) << exponent) - MULAW_BIAS;
	if code & 0x80 != 0 { -magnitude as i16 } else { magnitude as i16 }
}

pub fn alaw_decode(code: u8) -> i16 {
	let code = code ^ 0x55;
	let segment = u32::from((code & 0x70) >> 4);
	let mut magnitude = i32::from(code & 0x0F) << 4;
	magnitude += match segment {
		0 => 8,
		_ => 0x108,
	};
	if segment > 1 {
		magnitude <<= segment - 1;
	}
	if code & 0x80 != 0 { magnitude as i16 } else { -magnitude as i16 }
}

/// Encodes to the code whose decoded value is closest to `sample`. Ties go to the
/// smaller magnitude, then to the positive side, so silence maps to the usual
/// 0xFF (mu-law) and 0xD5 (A-law) codes.
pub fn mulaw_encode(sample: i16) -> u8 {
	static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
	TABLE.get_or_init(|| build_table(mulaw_decode))[index(sample)]
}

pub fn alaw_encode(sample: i16) -> u8 {
	static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
	TABLE.get_or_init(|| build_table(alaw_decode))[index(sample)]
}

fn index(sample: i16) -> usize {
	(i32::from(sample) - i32::from(i16::MIN)) as usize
}

/// Builds the sample -> code lookup (65536 entries) by sweeping the sorted code values.
fn build_table(decode: fn(u8) -> i16) -> Vec<u8> {
	// mu-law decodes both 0x7F and 0xFF to 0: sorting by code descending and
	// dropping repeated values keeps 0xFF
	let mut codes: Vec<(i16, u8)> = (0..=255u8).map(|c| (decode(c), c)).collect();
	codes.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
	codes.dedup_by_key(|entry| entry.0);

	// lexicographic: distance, then magnitude, then prefer non-negative
	let rank = |value: i16, sample: i32| {
		((i32::from(value) - sample).abs(), i32::from(value).abs(), value < 0)
	};

	let mut table = Vec::with_capacity(65_536);
	let mut best = 0;
	for sample in i32::from(i16::MIN)..=i32::from(i16::MAX) {
		while best + 1 < codes.len() && rank(codes[best + 1].0, sample) < rank(codes[best].0, sample) {
			best += 1;
		}
		table.push(codes[best].1);
	}
	table
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn mulaw_known_values() {
		assert_eq!(mulaw_encode(0), 0xFF);
		assert_eq!(mulaw_decode(0xFF), 0);
		assert_eq!(mulaw_decode(0x7F), 0);
		assert_eq!(mulaw_decode(0x80), 32_124);
		assert_eq!(mulaw_decode(0x00), -32_124);
		assert_eq!(mulaw_encode(i16::MAX), 0x80);
		assert_eq!(mulaw_encode(i16::MIN), 0x00);
	}

	#[test]
	fn alaw_known_values() {
		assert_eq!(alaw_encode(0), 0xD5);
		assert_eq!(alaw_decode(0xD5), 8);
		assert_eq!(alaw_decode(0x55), -8);
		assert_eq!(alaw_decode(0xAA), 32_256);
		assert_eq!(alaw_decode(0x2A), -32_256);
		assert_eq!(alaw_encode(i16::MAX), 0xAA);
		assert_eq!(alaw_encode(i16::MIN), 0x2A);
	}

	#[test]
	fn codes_are_stable_under_decode_then_encode() {
		for code in 0..=255u8 {
			// 0x7F is "negative zero" in mu-law and normalizes to 0xFF
			let expected = if code == 0x7F { 0xFF } else { code };
			assert_eq!(mulaw_encode(mulaw_decode(code)), expected, "mulaw {code:#04x}");
			assert_eq!(alaw_encode(alaw_decode(code)), code, "alaw {code:#04x}");
		}
	}

	#[test]
	fn encoder_always_picks_the_nearest_code() {
		for sample in i16::MIN..=i16::MAX {
			for (encode, decode) in
				[(mulaw_encode as fn(i16) -> u8, mulaw_decode as fn(u8) -> i16), (alaw_encode, alaw_decode)]
			{
				let chosen = (i32::from(decode(encode(sample))) - i32::from(sample)).abs();
				let best =
					(0..=255u8).map(|c| (i32::from(decode(c)) - i32::from(sample)).abs()).min().unwrap();
				assert_eq!(chosen, best, "sample {sample}");
			}
		}
	}

	#[test]
	fn quantization_error_stays_small() {
		for sample in (i16::MIN..=i16::MAX).step_by(7) {
			let magnitude = i32::from(sample).abs().max(256);
			let mulaw = i32::from(mulaw_decode(mulaw_encode(sample)));
			let alaw = i32::from(alaw_decode(alaw_encode(sample)));
			// segment width grows with magnitude: allow ~4% of the value (+ the clipping zone)
			let allowed = magnitude / 16 + 16;
			assert!((mulaw - i32::from(sample)).abs() <= allowed, "mulaw {sample} -> {mulaw}");
			assert!((alaw - i32::from(sample)).abs() <= allowed, "alaw {sample} -> {alaw}");
		}
	}
}
