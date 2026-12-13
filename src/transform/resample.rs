use crate::Message;
use crate::core::{
	AudioFrame, Channels, Frame, Resampler, SampleLayout, Time, TimeBase, Transform,
};
use crate::message::Result;

/// Converts the sample rate of interleaved audio.
///
/// Output frames hold f64 samples (so no precision is lost before the encoder
/// picks the final sample format) and carry a pts in the new sample rate.
/// The converter keeps state across frames and `flush` returns the tail.
pub struct Resample {
	resampler: Resampler,
	in_rate: u32,
	out_rate: u32,
	channels: Channels,
}

impl Resample {
	pub fn new(in_rate: u32, out_rate: u32, channels: u8) -> Result<Self> {
		let resampler = Resampler::new(in_rate, out_rate, usize::from(channels))?;
		Ok(Self { resampler, in_rate, out_rate, channels: Channels::from_count(channels) })
	}

	fn frame_from(&self, samples: Vec<f64>, first_output: u64) -> Option<Frame> {
		if samples.is_empty() {
			return None;
		}
		let mut frame = AudioFrame::from_f64(&samples, self.out_rate, self.channels);
		frame.pts = Some(Time::new(first_output, TimeBase::new(1, self.out_rate)));
		Some(Frame::Audio(frame))
	}
}

impl Transform for Resample {
	fn apply(&mut self, frame: Frame) -> Result<Frame> {
		let Frame::Audio(audio) = frame else {
			return Err(Message::Codec("resample only supports audio frames"));
		};
		if audio.layout != SampleLayout::Interleaved {
			return Err(Message::Codec("resample requires interleaved audio"));
		}
		if audio.sample_rate != self.in_rate {
			return Err(Message::Codec("frame sample rate differs from the resampler input rate"));
		}
		if audio.channels.count() != self.channels.count() {
			return Err(Message::Codec("frame channel count differs from the resampler"));
		}

		let first_output = self.resampler.output_position();
		let output = self.resampler.process(&audio.samples_f64());
		// an empty frame is how "nothing ready yet" is reported
		let mut frame = AudioFrame::from_f64(&output, self.out_rate, self.channels);
		frame.pts = Some(Time::new(first_output, TimeBase::new(1, self.out_rate)));
		Ok(Frame::Audio(frame))
	}

	fn name(&self) -> &'static str {
		"resample"
	}

	fn flush(&mut self) -> Result<Vec<Frame>> {
		let first_output = self.resampler.output_position();
		let tail = self.resampler.flush();
		Ok(self.frame_from(tail, first_output).into_iter().collect())
	}

	fn finish_analysis(&mut self) {
		// the analysis pass consumed a full stream: start the real pass from scratch
		self.resampler.reset();
	}
}
