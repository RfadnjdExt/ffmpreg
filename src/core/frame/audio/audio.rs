use crate::core::time::Time;

use super::format::{Channels, SampleFormat, SampleLayout};

#[derive(Debug, Clone)]
pub struct AudioFrame {
	pub data: Vec<u8>,
	pub sample_rate: u32,
	pub channels: Channels,
	pub format: SampleFormat,
	pub layout: SampleLayout,
	pub nb_samples: usize,
	pub pts: Option<Time>,
}

impl AudioFrame {
	pub fn new(
		data: Vec<u8>,
		sample_rate: u32,
		channels: Channels,
		format: SampleFormat,
		layout: SampleLayout,
	) -> Self {
		let nb_samples = match layout {
			SampleLayout::Interleaved => data.len() / (channels.count() as usize * format.bytes()),
			SampleLayout::Planar => data.len() / format.bytes(),
		};
		Self { data, sample_rate, channels, format, layout, nb_samples, pts: None }
	}

	/// Decodes interleaved little-endian samples of `format` to f64 with full
	/// scale at 1.0. Exact for every format, since f64 holds 32-bit integers.
	pub fn decode_samples(format: SampleFormat, data: &[u8]) -> Vec<f64> {
		match format {
			SampleFormat::S16 => data
				.chunks_exact(2)
				.map(|c| f64::from(i16::from_le_bytes([c[0], c[1]])) / 32_768.0)
				.collect(),
			SampleFormat::S32 => data
				.chunks_exact(4)
				.map(|c| f64::from(i32::from_le_bytes([c[0], c[1], c[2], c[3]])) / 2_147_483_648.0)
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

	/// This frame's samples as f64 (interleaved frames only meaningful).
	pub fn samples_f64(&self) -> Vec<f64> {
		Self::decode_samples(self.format, &self.data)
	}

	/// Builds an interleaved f64 frame from samples with full scale at 1.0.
	pub fn from_f64(samples: &[f64], sample_rate: u32, channels: Channels) -> Self {
		let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
		Self::new(data, sample_rate, channels, SampleFormat::F64, SampleLayout::Interleaved)
	}

	pub fn frame_size(&self) -> usize {
		match self.layout {
			SampleLayout::Interleaved => {
				self.nb_samples * self.channels.count() as usize * self.format.bytes()
			}
			SampleLayout::Planar => self.nb_samples * self.format.bytes(),
		}
	}

	pub fn is_planar(&self) -> bool {
		self.layout.is_planar()
	}
}
