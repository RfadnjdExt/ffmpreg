use crate::Message;
use crate::core::{AudioFrame, Channels, Frame, SampleLayout, Transform};
use crate::message::Result;

/// Changes the channel count of interleaved audio: any layout to mono
/// (average of all channels) or mono to any layout (copied to every channel).
/// Output frames hold f64 samples.
#[derive(Debug, Clone)]
pub struct Remix {
	target: u8,
}

impl Remix {
	pub fn new(target: u8) -> Self {
		Self { target }
	}

	/// Whether `from` channels can be converted to `to` channels.
	pub fn supports(from: u8, to: u8) -> bool {
		from == to || (from >= 1 && to >= 1 && (from == 1 || to == 1))
	}
}

impl Transform for Remix {
	fn apply(&mut self, frame: Frame) -> Result<Frame> {
		let Frame::Audio(audio) = frame else {
			return Err(Message::Codec("remix only supports audio frames"));
		};
		if audio.layout != SampleLayout::Interleaved {
			return Err(Message::Codec("remix requires interleaved audio"));
		}

		let from = audio.channels.count();
		let to = self.target;
		if !Remix::supports(from, to) {
			return Err(Message::Codec("unsupported channel conversion (only to or from mono)"));
		}

		let samples = audio.samples_f64();
		let mixed: Vec<f64> = if from == to {
			samples
		} else if to == 1 {
			samples
				.chunks_exact(usize::from(from))
				.map(|frame| frame.iter().sum::<f64>() / f64::from(from))
				.collect()
		} else {
			samples.iter().flat_map(|s| std::iter::repeat_n(*s, usize::from(to))).collect()
		};

		let mut out = AudioFrame::from_f64(&mixed, audio.sample_rate, Channels::from_count(to));
		out.pts = audio.pts;
		Ok(Frame::Audio(out))
	}

	fn name(&self) -> &'static str {
		"remix"
	}
}
