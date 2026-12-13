use crate::core::{Frame, Transform};
use crate::message::Result;

/// An ordered list of transforms that handles what single transforms cannot:
/// passing every frame through all stages, flushing stateful stages so their
/// tail flows through the stages after them, and the analysis pass.
///
/// Audio frames that end up with no samples (a resampler that has not seen
/// enough input yet) are dropped from the results.
#[derive(Default)]
pub struct Chain {
	transforms: Vec<Box<dyn Transform>>,
}

impl Chain {
	pub fn new(transforms: Vec<Box<dyn Transform>>) -> Self {
		Self { transforms }
	}

	pub fn is_empty(&self) -> bool {
		self.transforms.is_empty()
	}

	pub fn needs_analysis(&self) -> bool {
		self.transforms.iter().any(|t| t.needs_analysis())
	}

	/// Runs one frame through every transform.
	pub fn apply(&mut self, frame: Frame) -> Result<Vec<Frame>> {
		self.run(vec![frame], 0, false)
	}

	/// Ends the stream: returns what stateful transforms still held.
	pub fn flush(&mut self) -> Result<Vec<Frame>> {
		self.flush_stages(false)
	}

	/// First pass: lets transforms that need the whole stream inspect each frame.
	pub fn analyze(&mut self, frame: Frame) -> Result<()> {
		self.run(vec![frame], 0, true).map(drop)
	}

	/// Ends the first pass and prepares every transform for the real pass.
	pub fn finish_analysis(&mut self) -> Result<()> {
		self.flush_stages(true)?;
		for transform in &mut self.transforms {
			transform.finish_analysis();
		}
		Ok(())
	}

	fn flush_stages(&mut self, analyze: bool) -> Result<Vec<Frame>> {
		let mut out = Vec::new();
		for stage in 0..self.transforms.len() {
			let flushed = self.transforms[stage].flush()?;
			out.extend(self.run(flushed, stage + 1, analyze)?);
		}
		Ok(out)
	}

	fn run(
		&mut self,
		mut frames: Vec<Frame>,
		from_stage: usize,
		analyze: bool,
	) -> Result<Vec<Frame>> {
		for transform in self.transforms.iter_mut().skip(from_stage) {
			let mut next = Vec::with_capacity(frames.len());
			for frame in frames {
				if analyze {
					transform.analyze(&frame)?;
				}
				next.push(transform.apply(frame)?);
			}
			frames = next;
		}
		frames.retain(|frame| !matches!(frame, Frame::Audio(audio) if audio.nb_samples == 0));
		Ok(frames)
	}
}
