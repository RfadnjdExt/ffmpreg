use super::{peak_s16, s16_audio, scale_s16};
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
	peak: i32,
	analyzed: bool,
}

impl Normalize {
	pub fn new(target: f32) -> Self {
		Self { target, peak: 0, analyzed: false }
	}
}

impl Transform for Normalize {
	fn apply(&mut self, mut frame: Frame) -> Result<Frame> {
		let audio = s16_audio(&mut frame)?;
		let peak = if self.analyzed { self.peak } else { peak_s16(&audio.data) };
		if peak == 0 {
			return Ok(frame);
		}
		scale_s16(&mut audio.data, self.target * f32::from(i16::MAX) / peak as f32);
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
		let audio = s16_audio(&mut frame)?;
		self.peak = self.peak.max(peak_s16(&audio.data));
		Ok(())
	}

	fn finish_analysis(&mut self) {
		self.analyzed = true;
	}
}
