mod chain;
mod gain;
mod normalize;
mod remix;
mod resample;

pub use chain::Chain;
pub use gain::Gain;
pub use normalize::Normalize;
pub use remix::Remix;
pub use resample::Resample;

use crate::Message;
use crate::core::{AudioFrame, Frame, SampleFormat, SampleLayout, Transform};
use crate::message::Result;

/// Builds a transform from a CLI-style spec: `name` or `name=value`.
///
/// Available transforms: `gain=<factor>`, `normalize[=<peak 0..1>]`.
pub fn parse(spec: &str) -> std::result::Result<Box<dyn Transform>, String> {
	let spec = spec.trim();
	let (name, value) = match spec.split_once('=') {
		Some((name, value)) => (name.trim(), Some(value.trim())),
		None => (spec, None),
	};

	match name {
		"gain" => {
			let value = value.ok_or("gain needs a value, for example gain=2.0")?;
			let factor: f32 =
				value.parse().map_err(|_| format!("invalid gain value '{value}', expected a number"))?;
			if !factor.is_finite() || factor < 0.0 {
				return Err(format!("invalid gain value '{value}', must be a finite number >= 0"));
			}
			Ok(Box::new(Gain::new(factor)))
		}
		"normalize" => {
			let target: f32 = match value {
				None => 0.95,
				Some(v) => {
					v.parse().map_err(|_| format!("invalid normalize target '{v}', expected a number"))?
				}
			};
			if !target.is_finite() || target <= 0.0 || target > 1.0 {
				return Err(format!("invalid normalize target '{target}', must be in (0, 1]"));
			}
			Ok(Box::new(Normalize::new(target)))
		}
		"" => Err("empty transform name".to_string()),
		other => Err(format!("unknown transform '{other}' (available: gain, normalize)")),
	}
}

/// Returns the audio payload of an interleaved frame (any supported sample format).
fn interleaved_audio(frame: &mut Frame) -> Result<&mut AudioFrame> {
	match frame {
		Frame::Audio(audio) if audio.layout == SampleLayout::Interleaved => Ok(audio),
		Frame::Audio(_) => Err(Message::Codec("transform requires interleaved audio")),
		Frame::Video(_) => Err(Message::Codec("transform only supports audio frames")),
	}
}

/// The largest value a sample of this format can hold, as the reference for
/// "full scale": integers use their positive maximum and floats use 1.0.
fn full_scale(format: SampleFormat) -> f64 {
	match format {
		SampleFormat::S16 => f64::from(i16::MAX),
		SampleFormat::S32 => f64::from(i32::MAX),
		SampleFormat::F32 | SampleFormat::F64 => 1.0,
	}
}

/// Multiplies every sample by `factor`. Integer results round and clamp;
/// float samples are left unclamped so headroom survives until encoding.
fn scale(audio: &mut AudioFrame, factor: f64) {
	match audio.format {
		SampleFormat::S16 => {
			for chunk in audio.data.chunks_exact_mut(2) {
				let value = f64::from(i16::from_le_bytes([chunk[0], chunk[1]])) * factor;
				let scaled = value.round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
				chunk.copy_from_slice(&scaled.to_le_bytes());
			}
		}
		SampleFormat::S32 => {
			for chunk in audio.data.chunks_exact_mut(4) {
				let value =
					f64::from(i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])) * factor;
				let scaled = value.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
				chunk.copy_from_slice(&scaled.to_le_bytes());
			}
		}
		SampleFormat::F32 => {
			for chunk in audio.data.chunks_exact_mut(4) {
				let value = f64::from(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
				chunk.copy_from_slice(&((value * factor) as f32).to_le_bytes());
			}
		}
		SampleFormat::F64 => {
			for chunk in audio.data.chunks_exact_mut(8) {
				let value = f64::from_le_bytes([
					chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
				]);
				chunk.copy_from_slice(&(value * factor).to_le_bytes());
			}
		}
	}
}

/// Largest absolute sample value in the frame's own units (NaN is ignored).
fn peak(audio: &AudioFrame) -> f64 {
	match audio.format {
		SampleFormat::S16 => audio
			.data
			.chunks_exact(2)
			.map(|c| f64::from(i16::from_le_bytes([c[0], c[1]])).abs())
			.fold(0.0, f64::max),
		SampleFormat::S32 => audio
			.data
			.chunks_exact(4)
			.map(|c| f64::from(i32::from_le_bytes([c[0], c[1], c[2], c[3]])).abs())
			.fold(0.0, f64::max),
		SampleFormat::F32 => audio
			.data
			.chunks_exact(4)
			.map(|c| f64::from(f32::from_le_bytes([c[0], c[1], c[2], c[3]])).abs())
			.fold(0.0, f64::max),
		SampleFormat::F64 => audio
			.data
			.chunks_exact(8)
			.map(|c| f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]).abs())
			.fold(0.0, f64::max),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::core::Channels;

	fn frame(samples: &[i16]) -> Frame {
		let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
		Frame::Audio(AudioFrame::new(
			data,
			44_100,
			Channels::Mono,
			SampleFormat::S16,
			SampleLayout::Interleaved,
		))
	}

	fn float_frame(samples: &[f32]) -> Frame {
		let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
		Frame::Audio(AudioFrame::new(
			data,
			44_100,
			Channels::Mono,
			SampleFormat::F32,
			SampleLayout::Interleaved,
		))
	}

	fn samples(frame: &Frame) -> Vec<i16> {
		match frame {
			Frame::Audio(a) => a.data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect(),
			Frame::Video(_) => panic!("expected audio"),
		}
	}

	fn floats(frame: &Frame) -> Vec<f32> {
		match frame {
			Frame::Audio(a) => {
				a.data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
			}
			Frame::Video(_) => panic!("expected audio"),
		}
	}

	#[test]
	fn gain_scales_and_clamps() {
		let mut gain = Gain::new(2.0);
		let out = gain.apply(frame(&[100, -100, 20_000, -20_000])).unwrap();
		assert_eq!(samples(&out), vec![200, -200, i16::MAX, i16::MIN]);
	}

	#[test]
	fn gain_on_float_keeps_headroom() {
		let mut gain = Gain::new(4.0);
		let out = gain.apply(float_frame(&[0.5, -0.25])).unwrap();
		assert_eq!(floats(&out), vec![2.0, -1.0]);
	}

	#[test]
	fn gain_on_s32_clamps_at_full_scale() {
		let data: Vec<u8> =
			[1_000_000_000i32, -1_000_000_000].iter().flat_map(|s| s.to_le_bytes()).collect();
		let frame = Frame::Audio(AudioFrame::new(
			data,
			48_000,
			Channels::Mono,
			SampleFormat::S32,
			SampleLayout::Interleaved,
		));
		let out = Gain::new(4.0).apply(frame).unwrap();
		let Frame::Audio(audio) = out else { panic!("expected audio") };
		let values: Vec<i32> =
			audio.data.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
		assert_eq!(values, vec![i32::MAX, i32::MIN]);
	}

	#[test]
	fn normalize_without_analysis_uses_frame_peak() {
		let mut normalize = Normalize::new(0.5);
		let out = normalize.apply(frame(&[1000, -2000])).unwrap();
		let peak = samples(&out).iter().map(|s| i32::from(*s).abs()).max().unwrap();
		assert!((peak - 16_384).abs() <= 1, "peak was {peak}");
	}

	#[test]
	fn normalize_float_targets_unit_peak() {
		let mut normalize = Normalize::new(0.5);
		let out = normalize.apply(float_frame(&[0.1, -0.2])).unwrap();
		assert_eq!(floats(&out), vec![0.25, -0.5]);
	}

	#[test]
	fn normalize_with_analysis_uses_global_peak() {
		let mut normalize = Normalize::new(0.5);
		assert!(normalize.needs_analysis());
		normalize.analyze(&frame(&[1000])).unwrap();
		normalize.analyze(&frame(&[4000, -2000])).unwrap();
		normalize.finish_analysis();

		let quiet = normalize.apply(frame(&[1000])).unwrap();
		let loud = normalize.apply(frame(&[4000])).unwrap();
		// the same factor is used for both frames
		assert_eq!(samples(&quiet), vec![4096]);
		assert!((i32::from(samples(&loud)[0]) - 16_384).abs() <= 1);
	}

	#[test]
	fn normalize_leaves_silence_untouched() {
		let mut normalize = Normalize::new(0.9);
		let out = normalize.apply(frame(&[0, 0, 0])).unwrap();
		assert_eq!(samples(&out), vec![0, 0, 0]);
	}

	#[test]
	fn parse_accepts_and_rejects_specs() {
		assert_eq!(parse("gain=1.5").unwrap().name(), "gain");
		assert_eq!(parse("normalize").unwrap().name(), "normalize");
		assert_eq!(parse("normalize=0.9").unwrap().name(), "normalize");
		assert!(parse("gain").is_err());
		assert!(parse("gain=abc").is_err());
		assert!(parse("gain=-1").is_err());
		assert!(parse("normalize=0").is_err());
		assert!(parse("normalize=1.5").is_err());
		assert!(parse("echo=1").is_err());
	}

	fn f64_frame(samples: &[f64], channels: Channels, rate: u32) -> Frame {
		Frame::Audio(AudioFrame::from_f64(samples, rate, channels))
	}

	fn all_samples(frames: &[Frame]) -> Vec<f64> {
		frames
			.iter()
			.flat_map(|f| match f {
				Frame::Audio(a) => a.samples_f64(),
				Frame::Video(_) => panic!("expected audio"),
			})
			.collect()
	}

	#[test]
	fn remix_averages_to_mono_and_duplicates_from_mono() {
		let stereo = f64_frame(&[0.2, 0.6, -0.4, 0.0], Channels::Stereo, 8_000);
		let mono = Remix::new(1).apply(stereo).unwrap();
		let Frame::Audio(mono_audio) = &mono else { panic!("expected audio") };
		assert_eq!(mono_audio.channels, Channels::Mono);
		let values = all_samples(std::slice::from_ref(&mono));
		assert!((values[0] - 0.4).abs() < 1e-12 && (values[1] + 0.2).abs() < 1e-12, "{values:?}");

		let stereo = Remix::new(2).apply(mono).unwrap();
		let Frame::Audio(stereo_audio) = &stereo else { panic!("expected audio") };
		assert_eq!(stereo_audio.channels, Channels::Stereo);
		assert_eq!(stereo_audio.nb_samples, 2);
		let values = all_samples(std::slice::from_ref(&stereo));
		assert!((values[0] - values[1]).abs() < 1e-12 && (values[2] - values[3]).abs() < 1e-12);
	}

	#[test]
	fn remix_rejects_unsupported_layouts() {
		let frame = f64_frame(&[0.0; 12], Channels::Surround51, 8_000);
		assert!(Remix::new(2).apply(frame).is_err());
		assert!(Remix::supports(2, 1) && Remix::supports(1, 6) && Remix::supports(2, 2));
		assert!(!Remix::supports(2, 6) && !Remix::supports(6, 2));
	}

	#[test]
	fn resample_tags_frames_with_the_new_rate_and_pts() {
		let mut resample = Resample::new(8_000, 16_000, 1).unwrap();
		let input: Vec<f64> = vec![0.25; 4_000];
		let first = resample.apply(f64_frame(&input, Channels::Mono, 8_000)).unwrap();
		let Frame::Audio(audio) = &first else { panic!("expected audio") };
		assert_eq!(audio.sample_rate, 16_000);
		assert_eq!(audio.pts.unwrap().ticks(), 0);
		let produced = audio.nb_samples as u64;
		assert!(produced > 0);

		let second = resample.apply(f64_frame(&input, Channels::Mono, 8_000)).unwrap();
		let Frame::Audio(audio) = &second else { panic!("expected audio") };
		assert_eq!(audio.pts.unwrap().ticks(), produced);
	}

	#[test]
	fn resample_rejects_mismatched_frames() {
		let mut resample = Resample::new(8_000, 16_000, 1).unwrap();
		assert!(resample.apply(f64_frame(&[0.0; 8], Channels::Mono, 44_100)).is_err());
		assert!(resample.apply(f64_frame(&[0.0; 8], Channels::Stereo, 8_000)).is_err());
	}

	#[test]
	fn chain_sends_the_resampler_tail_through_later_stages() {
		// a constant 0.1 signal, upsampled 2x and then amplified 2x:
		// every output sample, including the flushed tail, must be 0.2 away from the edges
		let mut chain = Chain::new(vec![
			Box::new(Resample::new(8_000, 16_000, 1).unwrap()),
			Box::new(Gain::new(2.0)),
		]);
		let mut frames = Vec::new();
		for _ in 0..10 {
			frames.extend(chain.apply(f64_frame(&[0.1; 1000], Channels::Mono, 8_000)).unwrap());
		}
		frames.extend(chain.flush().unwrap());

		let samples = all_samples(&frames);
		assert_eq!(samples.len(), 20_000);
		for (i, v) in samples[1500..18_500].iter().enumerate() {
			assert!((v - 0.2).abs() < 1e-9, "sample {}: {v}", i + 1500);
		}
		// the tail was flushed through the gain stage, not left at 0.1-scale
		assert!(samples[19_000] > 0.15, "{}", samples[19_000]);
	}

	#[test]
	fn chain_analysis_pass_gives_an_exact_normalized_peak() {
		let signal: Vec<f64> = (0..8_000).map(|i| 0.1 * (i as f64 * 0.05).sin()).collect();
		let build = || {
			Chain::new(vec![
				Box::new(Resample::new(8_000, 12_000, 1).unwrap()) as Box<dyn Transform>,
				Box::new(Normalize::new(0.5)),
			])
		};
		assert!(build().needs_analysis());

		let mut chain = build();
		for part in signal.chunks(1000) {
			chain.analyze(f64_frame(part, Channels::Mono, 8_000)).unwrap();
		}
		chain.finish_analysis().unwrap();

		let mut frames = Vec::new();
		for part in signal.chunks(1000) {
			frames.extend(chain.apply(f64_frame(part, Channels::Mono, 8_000)).unwrap());
		}
		frames.extend(chain.flush().unwrap());

		let samples = all_samples(&frames);
		assert_eq!(samples.len(), 12_000);
		let peak = samples.iter().fold(0.0f64, |m, v| m.max(v.abs()));
		assert!((peak - 0.5).abs() < 1e-9, "peak {peak}");
	}
}
