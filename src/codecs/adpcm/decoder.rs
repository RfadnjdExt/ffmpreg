use super::format::AdpcmFormat;
use super::{ima, ms};
use crate::Message;
use crate::core::{
	self, AudioFrame, AudioState, Channels, CodecState, DecodeOut, Frame, Packet, SampleFormat,
	SampleLayout, State, Time, TimeBase,
};
use crate::message::Result;

/// Decodes ADPCM into interleaved 16-bit frames. Every packet must be exactly
/// one block; a packet `duration` shorter than the block marks trailing padding,
/// which is dropped.
#[derive(Debug, Clone, Copy)]
pub struct AdpcmDecoder {
	format: AdpcmFormat,
}

impl AdpcmDecoder {
	pub fn new(format: AdpcmFormat) -> Self {
		Self { format }
	}
}

pub(super) fn audio_state(p: &core::Parameters) -> State {
	State::Audio(AudioState {
		sample_rate: p.sample_rate.unwrap_or(44_100),
		channels: Channels::from_count(p.channels.unwrap_or(2)),
		format: SampleFormat::S16,
		layout: SampleLayout::Interleaved,
		frame_size: 0,
		codec_state: CodecState { extradata: Vec::new(), pts: None, dts: None, last_pts: None },
		samples_consumed: 0,
		samples_produced: 0,
		buffer: Vec::new(),
	})
}

impl core::Decoder for AdpcmDecoder {
	fn create_state(&self, parameters: &core::Parameters) -> State {
		audio_state(parameters)
	}

	fn decode(&self, state: &mut State, packet: Packet) -> Result<DecodeOut<State>> {
		let State::Audio(audio) = state else {
			return Err(Message::Codec("adpcm decoder needs an audio state"));
		};
		let channels = audio.channels.count();
		if !self.format.supports_channels(channels) {
			return Err(Message::Codec("unsupported adpcm channel count"));
		}

		let channels = usize::from(channels);
		let mut samples = match self.format {
			AdpcmFormat::ImaWav => ima::decode_block(&packet.data, channels)?,
			AdpcmFormat::Ms => ms::decode_block(&packet.data, channels)?,
		};
		if let Some(duration) = packet.duration {
			let wanted = usize::try_from(duration.ticks()).unwrap_or(usize::MAX);
			samples.truncate(wanted.saturating_mul(channels));
		}

		let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
		let mut frame = AudioFrame::new(
			data,
			audio.sample_rate,
			audio.channels,
			SampleFormat::S16,
			SampleLayout::Interleaved,
		);
		let computed = Time::new(audio.samples_produced, TimeBase::new(1, audio.sample_rate));
		frame.pts = packet.pts.or(Some(computed));
		audio.samples_consumed += frame.nb_samples as u64;
		audio.samples_produced += frame.nb_samples as u64;

		Ok(DecodeOut { value: vec![Frame::Audio(frame)], state: state.clone() })
	}

	fn flush(&self, state: &mut State) -> Result<DecodeOut<State>> {
		Ok(DecodeOut { value: Vec::new(), state: state.clone() })
	}
}
