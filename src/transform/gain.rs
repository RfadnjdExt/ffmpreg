use super::{interleaved_audio, scale};
use crate::core::{Frame, Transform};
use crate::message::Result;

/// Multiplies every sample by a constant factor.
///
/// Works on interleaved 16-bit, 32-bit, f32 and f64 frames. Integer results are
/// clamped, so large factors clip instead of wrapping around; float samples are
/// left unclamped.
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
		let audio = interleaved_audio(&mut frame)?;
		scale(audio, f64::from(self.factor));
		Ok(frame)
	}

	fn name(&self) -> &'static str {
		"gain"
	}
}
