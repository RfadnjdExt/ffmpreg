use super::{s16_audio, scale_s16};
use crate::core::{Frame, Transform};
use crate::message::Result;

/// Multiplies every sample by a constant factor (16-bit interleaved audio).
/// Results are clamped, so large factors clip instead of wrapping around.
#[derive(Debug, Clone)]
pub struct Gain {
	factor: f32,
}

impl Gain {
	pub fn new(factor: f32) -> Self {
		Self { factor }
	}
}

impl Transform for Gain {
	fn apply(&mut self, mut frame: Frame) -> Result<Frame> {
		let audio = s16_audio(&mut frame)?;
		scale_s16(&mut audio.data, self.factor);
		Ok(frame)
	}

	fn name(&self) -> &'static str {
		"gain"
	}
}
