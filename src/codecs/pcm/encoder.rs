use super::convert::{from_frame_bytes, require_interleaved};
use super::decoder::audio_state;
use super::format::PcmFormat;
use crate::Message;
use crate::core::{self, EncodeOut, Frame, Packet, State, StreamId, Time, TimeBase};
use crate::message::Result;

/// Encodes interleaved audio frames of any supported sample format into packed PCM / G.711.
#[derive(Debug, Clone, Copy)]
pub struct PcmEncoder {
	stream_id: StreamId,
	format: PcmFormat,
}

impl PcmEncoder {
	pub fn new(stream_id: StreamId, format: PcmFormat) -> Self {
		Self { stream_id, format }
	}

	pub fn format(&self) -> PcmFormat {
		self.format
	}
}

impl core::Encoder for PcmEncoder {
	fn create_state(&self, parameters: &core::Parameters) -> State {
		audio_state(self.format, parameters)
	}

	fn encode(&self, state: &mut State, frame: Frame) -> Result<EncodeOut<State>> {
		let Frame::Audio(audio) = frame else {
			return Err(Message::Codec("pcm encoder only accepts audio frames"));
		};
		require_interleaved(audio.layout)?;

		let data = from_frame_bytes(audio.format, self.format, &audio.data)?;
		let samples = audio.nb_samples as u64;

		if let State::Audio(state) = state {
			state.samples_consumed += samples;
			state.samples_produced += samples;
		}

		let duration = Time::new(samples, TimeBase::new(1, audio.sample_rate));
		let packet = Packet {
			stream_id: self.stream_id,
			data,
			pts: audio.pts,
			dts: audio.pts,
			duration: Some(duration),
		};
		Ok(EncodeOut { value: vec![packet], state: state.clone() })
	}

	fn flush(&self, state: &mut State) -> Result<EncodeOut<State>> {
		Ok(EncodeOut { value: Vec::new(), state: state.clone() })
	}
}
