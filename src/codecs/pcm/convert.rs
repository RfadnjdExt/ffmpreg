use super::format::PcmFormat;
use super::g711;
use crate::Message;
use crate::core::SampleFormat;
use crate::message::Result;

const S16_SCALE: f64 = 32_768.0;
const S24_SCALE: f64 = 8_388_608.0;
const S32_SCALE: f64 = 2_147_483_648.0;

/// Converts encoded samples into the in-memory frame format of `format`
/// (see [`PcmFormat::frame_format`]). Trailing bytes that do not form a whole
/// sample are ignored.
pub fn to_frame_bytes(format: PcmFormat, bytes: &[u8]) -> Vec<u8> {
	match format {
		PcmFormat::S16 | PcmFormat::S32 | PcmFormat::F32 | PcmFormat::F64 => {
			let width = format.bytes_per_sample();
			bytes[..bytes.len() / width * width].to_vec()
		}
		PcmFormat::U8 => {
			bytes.iter().flat_map(|b| ((i16::from(*b) - 128) << 8).to_le_bytes()).collect()
		}
		PcmFormat::S24 => bytes
			.chunks_exact(3)
			.flat_map(|c| i32::from_le_bytes([0, c[0], c[1], c[2]]).to_le_bytes())
			.collect(),
		PcmFormat::ALaw => bytes.iter().flat_map(|b| g711::alaw_decode(*b).to_le_bytes()).collect(),
		PcmFormat::MuLaw => bytes.iter().flat_map(|b| g711::mulaw_decode(*b).to_le_bytes()).collect(),
	}
}

/// Converts interleaved frame samples of `source` into the encoded bytes of `target`.
/// Integer widening is lossless, narrowing rounds to nearest and clamps, and float
/// input outside [-1, 1) clips when the target is an integer format.
pub fn from_frame_bytes(source: SampleFormat, target: PcmFormat, data: &[u8]) -> Result<Vec<u8>> {
	// identical layout: nothing to convert
	if target.frame_format() == source
		&& matches!(target, PcmFormat::S16 | PcmFormat::S32 | PcmFormat::F32 | PcmFormat::F64)
	{
		let width = source.bytes();
		return Ok(data[..data.len() / width * width].to_vec());
	}

	let samples = normalized(source, data);
	let mut out = Vec::with_capacity(samples.len() * target.bytes_per_sample());
	for value in samples {
		match target {
			PcmFormat::U8 => out.push(((value * 128.0).round() + 128.0).clamp(0.0, 255.0) as u8),
			PcmFormat::S16 => out.extend_from_slice(&to_i16(value).to_le_bytes()),
			PcmFormat::S24 => {
				let v = (value * S24_SCALE).round().clamp(-S24_SCALE, S24_SCALE - 1.0) as i32;
				out.extend_from_slice(&v.to_le_bytes()[..3]);
			}
			PcmFormat::S32 => {
				let v = (value * S32_SCALE).round().clamp(-S32_SCALE, S32_SCALE - 1.0) as i32;
				out.extend_from_slice(&v.to_le_bytes());
			}
			PcmFormat::F32 => out.extend_from_slice(&(value as f32).to_le_bytes()),
			PcmFormat::F64 => out.extend_from_slice(&value.to_le_bytes()),
			PcmFormat::ALaw => out.push(g711::alaw_encode(to_i16(value))),
			PcmFormat::MuLaw => out.push(g711::mulaw_encode(to_i16(value))),
		}
	}
	Ok(out)
}

fn to_i16(value: f64) -> i16 {
	(value * S16_SCALE).round().clamp(-S16_SCALE, S16_SCALE - 1.0) as i16
}

/// Reads samples as f64 scaled so that full scale is 1.0. Exact for every
/// supported source format, since f64 holds 32-bit integers without loss.
fn normalized(format: SampleFormat, data: &[u8]) -> Vec<f64> {
	match format {
		SampleFormat::S16 => data
			.chunks_exact(2)
			.map(|c| f64::from(i16::from_le_bytes([c[0], c[1]])) / S16_SCALE)
			.collect(),
		SampleFormat::S32 => data
			.chunks_exact(4)
			.map(|c| f64::from(i32::from_le_bytes([c[0], c[1], c[2], c[3]])) / S32_SCALE)
			.collect(),
		SampleFormat::F32 => data
			.chunks_exact(4)
			.map(|c| f64::from(f32::from_le_bytes([c[0], c[1], c[2], c[3]])))
			.collect(),
		SampleFormat::F64 => data
			.chunks_exact(8)
			.map(|c| f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
			.collect(),
	}
}

pub fn require_interleaved(layout: crate::core::SampleLayout) -> Result<()> {
	if layout.is_planar() {
		return Err(Message::Codec("planar audio is not supported by the pcm codec"));
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Encoded bytes -> frame -> encoded bytes of the same codec.
	fn round_trip(format: PcmFormat, bytes: &[u8]) -> Vec<u8> {
		let frame = to_frame_bytes(format, bytes);
		from_frame_bytes(format.frame_format(), format, &frame).unwrap()
	}

	#[test]
	fn lossless_formats_round_trip_exactly() {
		let u8s: Vec<u8> = (0..=255).collect();
		assert_eq!(round_trip(PcmFormat::U8, &u8s), u8s);

		let s16: Vec<u8> = (i16::MIN..=i16::MAX).step_by(5).flat_map(|v| v.to_le_bytes()).collect();
		assert_eq!(round_trip(PcmFormat::S16, &s16), s16);

		let s24: Vec<u8> = [-8_388_608i32, -1, 0, 1, 12_345, 8_388_607]
			.iter()
			.flat_map(|v| v.to_le_bytes()[..3].to_vec())
			.collect();
		assert_eq!(round_trip(PcmFormat::S24, &s24), s24);

		let s32: Vec<u8> =
			[i32::MIN, -1, 0, 1, 123_456_789, i32::MAX].iter().flat_map(|v| v.to_le_bytes()).collect();
		assert_eq!(round_trip(PcmFormat::S32, &s32), s32);

		let f32s: Vec<u8> =
			[-1.0f32, -0.25, 0.0, 0.1, 0.999].iter().flat_map(|v| v.to_le_bytes()).collect();
		assert_eq!(round_trip(PcmFormat::F32, &f32s), f32s);
	}

	#[test]
	fn widening_then_narrowing_is_lossless() {
		let s16: Vec<u8> = (i16::MIN..=i16::MAX).step_by(3).flat_map(|v| v.to_le_bytes()).collect();
		for wider in [PcmFormat::S24, PcmFormat::S32, PcmFormat::F32, PcmFormat::F64] {
			let wide = from_frame_bytes(SampleFormat::S16, wider, &s16).unwrap();
			let wide_frame = to_frame_bytes(wider, &wide);
			let back = from_frame_bytes(wider.frame_format(), PcmFormat::S16, &wide_frame).unwrap();
			assert_eq!(back, s16, "s16 -> {:?} -> s16", wider);
		}

		let u8s: Vec<u8> = (0..=255).collect();
		let s16 =
			from_frame_bytes(SampleFormat::S16, PcmFormat::S16, &to_frame_bytes(PcmFormat::U8, &u8s))
				.unwrap();
		let back = from_frame_bytes(SampleFormat::S16, PcmFormat::U8, &s16).unwrap();
		assert_eq!(back, u8s);
	}

	#[test]
	fn narrowing_rounds_and_clamps() {
		// 0x0001_8000 is exactly 1.5 in the s16 scale: rounds away from zero to 2
		let s32 = [0x0001_8000i32, -0x0001_8000, i32::MAX, i32::MIN]
			.iter()
			.flat_map(|v| v.to_le_bytes())
			.collect::<Vec<u8>>();
		let out = from_frame_bytes(SampleFormat::S32, PcmFormat::S16, &s32).unwrap();
		let values: Vec<i16> = out.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
		assert_eq!(values, vec![2, -2, i16::MAX, i16::MIN]);
	}

	#[test]
	fn float_overshoot_clips_instead_of_wrapping() {
		let f32s: Vec<u8> = [2.0f32, -2.0, 0.5].iter().flat_map(|v| v.to_le_bytes()).collect();
		let out = from_frame_bytes(SampleFormat::F32, PcmFormat::S16, &f32s).unwrap();
		let values: Vec<i16> = out.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
		assert_eq!(values, vec![i16::MAX, i16::MIN, 16_384]);
	}

	#[test]
	fn nan_becomes_silence() {
		let f32s: Vec<u8> = f32::NAN.to_le_bytes().to_vec();
		let out = from_frame_bytes(SampleFormat::F32, PcmFormat::S16, &f32s).unwrap();
		assert_eq!(out, vec![0, 0]);
	}

	#[test]
	fn g711_decodes_to_s16_and_back() {
		let codes: Vec<u8> = (0..=255).collect();
		let alaw = round_trip(PcmFormat::ALaw, &codes);
		assert_eq!(alaw, codes);
		let mulaw = round_trip(PcmFormat::MuLaw, &codes);
		let expected: Vec<u8> = codes.iter().map(|c| if *c == 0x7F { 0xFF } else { *c }).collect();
		assert_eq!(mulaw, expected);
	}

	#[test]
	fn partial_trailing_sample_is_dropped() {
		assert_eq!(to_frame_bytes(PcmFormat::S16, &[1, 0, 2]), vec![1, 0]);
		assert_eq!(to_frame_bytes(PcmFormat::S24, &[1, 2, 3, 4, 5]).len(), 4);
	}
}
