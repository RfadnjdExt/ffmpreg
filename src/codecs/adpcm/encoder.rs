use super::decoder::audio_state;
use super::format::{AdpcmFormat, BlockLayout};
use super::{ima, ms};
use crate::Message;
use crate::codecs::pcm::PcmFormat;
use crate::codecs::pcm::convert::{from_frame_bytes, require_interleaved};
use crate::core::{self, AudioState, EncodeOut, Frame, Packet, State, StreamId, Time, TimeBase};
use crate::message::Result;

/// Encodes interleaved audio into ADPCM, one packet per block. Frames of any
/// size are accepted; `flush` writes the last, partly filled block.
#[derive(Debug, Clone, Copy)]
pub struct AdpcmEncoder {
	stream_id: StreamId,
	format: AdpcmFormat,
	layout: BlockLayout,
}

impl AdpcmEncoder {
	pub fn new(stream_id: StreamId, format: AdpcmFormat, layout: BlockLayout) -> Self {
		Self { stream_id, format, layout }
	}

	/// Turns the first `valid` samples per channel of the buffer into a block.
	/// The packet's duration tells the muxer how much of it is real audio.
	fn encode_block(&self, audio: &mut AudioState, valid: usize) -> Packet {
		let channels = usize::from(audio.channels.count());
		let count = usize::from(self.layout.samples_per_block);
		let taken = valid * channels * 2;
		let mut samples: Vec<i16> = audio
			.buffer
			.drain(..taken)
			.collect::<Vec<u8>>()
			.chunks_exact(2)
			.map(|c| i16::from_le_bytes([c[0], c[1]]))
			.collect();
		samples.resize(count * channels, 0);

		let mut data = match self.format {
			AdpcmFormat::ImaWav => {
				let indices = &mut audio.codec_state.extradata;
				indices.resize(channels, 0);
				ima::encode_block(&samples, channels, indices)
			}
			AdpcmFormat::Ms => ms::encode_block(&samples, channels, count),
		};
		data.resize(usize::from(self.layout.block_align), 0);

		let base = TimeBase::new(1, audio.sample_rate);
		let pts = Some(Time::new(audio.samples_produced, base));
		audio.samples_produced += valid as u64;

		Packet {
			stream_id: self.stream_id,
			data,
			pts,
			dts: pts,
			duration: Some(Time::new(valid as u64, base)),
		}
	}
}

impl core::Encoder for AdpcmEncoder {
	fn create_state(&self, parameters: &core::Parameters) -> State {
		audio_state(parameters)
	}

	fn encode(&self, state: &mut State, frame: Frame) -> Result<EncodeOut<State>> {
		let Frame::Audio(frame) = frame else {
			return Err(Message::Codec("adpcm encoder only accepts audio frames"));
		};
		let State::Audio(audio) = state else {
			return Err(Message::Codec("adpcm encoder needs an audio state"));
		};
		require_interleaved(frame.layout)?;
		if frame.channels != audio.channels || !self.format.supports_channels(frame.channels.count()) {
			return Err(Message::Codec("unsupported adpcm channel count"));
		}

		let data = from_frame_bytes(frame.format, PcmFormat::S16, &frame.data)?;
		audio.samples_consumed += frame.nb_samples as u64;
		audio.buffer.extend_from_slice(&data);

		let count = usize::from(self.layout.samples_per_block);
		let block_bytes = count * usize::from(audio.channels.count()) * 2;
		let mut packets = Vec::new();
		while block_bytes > 0 && audio.buffer.len() >= block_bytes {
			packets.push(self.encode_block(audio, count));
		}
		Ok(EncodeOut { value: packets, state: state.clone() })
	}

	fn flush(&self, state: &mut State) -> Result<EncodeOut<State>> {
		let mut packets = Vec::new();
		if let State::Audio(audio) = state {
			let valid = audio.buffer.len() / (usize::from(audio.channels.count()) * 2).max(1);
			if valid > 0 {
				packets.push(self.encode_block(audio, valid));
			}
		}
		Ok(EncodeOut { value: packets, state: state.clone() })
	}
}
