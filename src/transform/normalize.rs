use super::{full_scale, interleaved_audio, peak, scale};
use crate::core::{Frame, Transform};
use crate::message::Result;

/// Scales audio so its peak reaches `target` (a fraction of full scale).
///
/// When the pipeline runs the analysis pass (`needs_analysis`), one factor
/// computed from the loudest sample of the whole stream is applied to every
/// frame, which preserves dynamics. Without it, `apply` falls back to the
/// peak of each individual frame, which is what a library user calling
/// `apply` on a single frame gets.
#[derive(Debug, Clone)]
pub struct Normalize {
	target: f32,
	peak: f64,
	analyzed: bool,
}

impl Normalize {
	pub fn new(target: f32) -> Self {
		Self { target, peak: 0.0, analyzed: false }
	}
}

impl Transform for Normalize {
	fn apply(&mut self, mut frame: Frame) -> Result<Frame> {
		let audio = interleaved_audio(&mut frame)?;
		let peak = if self.analyzed { self.peak } else { peak(audio) };
		if peak <= 0.0 || !peak.is_finite() {
			return Ok(frame);
		}
		let factor = f64::from(self.target) * full_scale(audio.format) / peak;
		scale(audio, factor);
		Ok(frame)
	}

	fn name(&self) -> &'static str {
		"normalize"
	}

	fn needs_analysis(&self) -> bool {
		true
	}

	fn analyze(&mut self, frame: &Frame) -> Result<()> {
		let mut frame = frame.clone();
		let audio = interleaved_audio(&mut frame)?;
		self.peak = self.peak.max(peak(audio));
		Ok(())
	}

	fn finish_analysis(&mut self) {
		self.analyzed = true;
	}
}
