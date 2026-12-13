use super::convert::to_frame_bytes;
use super::format::PcmFormat;
use crate::Message;
use crate::core::{
	self, AudioFrame, AudioState, Channels, CodecState, DecodeOut, Frame, Packet, SampleLayout,
	State, Time, TimeBase,
};
use crate::message::Result;

/// Decodes packed little-endian PCM (and G.711) packets into interleaved frames.
#[derive(Debug, Clone, Copy)]
pub struct PcmDecoder {
	format: PcmFormat,
}

impl PcmDecoder {
	pub fn new(format: PcmFormat) -> Self {
		Self { format }
	}

	pub fn format(&self) -> PcmFormat {
		self.format
	}
}

pub(super) fn audio_state(format: PcmFormat, p: &core::Parameters) -> State {
	State::Audio(AudioState {
		sample_rate: p.sample_rate.unwrap_or(44_100),
		channels: Channels::from_count(p.channels.unwrap_or(2)),
		format: format.frame_format(),
		layout: SampleLayout::Interleaved,
		frame_size: 0,
		codec_state: CodecState { extradata: Vec::new(), pts: None, dts: None, last_pts: None },
		samples_consumed: 0,
		samples_produced: 0,
		buffer: Vec::new(),
	})
}

impl core::Decoder for PcmDecoder {
	fn create_state(&self, parameters: &core::Parameters) -> State {
		audio_state(self.format, parameters)
	}

	fn decode(&self, state: &mut State, packet: Packet) -> Result<DecodeOut<State>> {
		let State::Audio(audio) = state else {
			return Err(Message::Codec("pcm decoder needs an audio state"));
		};

		let sample_bytes = self.format.bytes_per_sample();
		let frame_bytes = usize::from(audio.channels.count()) * sample_bytes;
		if frame_bytes == 0 {
			return Err(Message::Codec("invalid channel count"));
		}

		// a packet may end in the middle of a sample frame: carry the rest over
		let had_leftover = !audio.buffer.is_empty();
		audio.buffer.extend_from_slice(&packet.data);
		let usable = audio.buffer.len() / frame_bytes * frame_bytes;
		if usable == 0 {
			return Ok(DecodeOut { value: Vec::new(), state: state.clone() });
		}
		let rest = audio.buffer.split_off(usable);
		let chunk = std::mem::replace(&mut audio.buffer, rest);

		let data = to_frame_bytes(self.format, &chunk);
		let mut frame = AudioFrame::new(
			data,
			audio.sample_rate,
			audio.channels,
			audio.format,
			SampleLayout::Interleaved,
		);

		let time_base = TimeBase::new(1, audio.sample_rate);
		let computed = Time::new(audio.samples_produced, time_base);
		frame.pts = match packet.pts {
			Some(pts) if !had_leftover => Some(pts),
			_ => Some(computed),
		};
		audio.samples_consumed += (usable / frame_bytes) as u64;
		audio.samples_produced += frame.nb_samples as u64;

		Ok(DecodeOut { value: vec![Frame::Audio(frame)], state: state.clone() })
	}

	fn flush(&self, state: &mut State) -> Result<DecodeOut<State>> {
		// bytes left over that never completed a sample frame cannot be decoded
		if let State::Audio(audio) = state {
			audio.buffer.clear();
		}
		Ok(DecodeOut { value: Vec::new(), state: state.clone() })
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::core::{CodecId, Decoder, Parameters, SampleFormat, StreamId};

	fn params(channels: u8) -> Parameters {
		Parameters {
			codec: CodecId::new("pcm_s16le"),
			profile: None,
			bitrate: None,
			sample_rate: Some(8_000),
			channels: Some(channels),
			width: None,
			height: None,
			pixel_format: None,
		}
	}

	fn packet(data: &[u8]) -> Packet {
		Packet::new(StreamId(0), data.to_vec())
	}

	fn frames(out: DecodeOut<State>) -> Vec<AudioFrame> {
		out
			.value
			.into_iter()
			.map(|f| match f {
				Frame::Audio(a) => a,
				Frame::Video(_) => panic!("expected audio"),
			})
			.collect()
	}

	#[test]
	fn decodes_with_real_sample_count_and_pts() {
		let decoder = PcmDecoder::new(PcmFormat::S24);
		let mut state = decoder.create_state(&params(2));

		// 2 channels * 3 bytes = 6 bytes per sample frame; two sample frames
		let out = frames(decoder.decode(&mut state, packet(&[0; 12])).unwrap());
		assert_eq!(out.len(), 1);
		assert_eq!(out[0].nb_samples, 2);
		assert_eq!(out[0].format, SampleFormat::S32);
		assert_eq!(out[0].pts.unwrap().ticks(), 0);

		let out = frames(decoder.decode(&mut state, packet(&[0; 6])).unwrap());
		assert_eq!(out[0].pts.unwrap().ticks(), 2);
	}

	#[test]
	fn carries_partial_sample_frames_between_packets() {
		let decoder = PcmDecoder::new(PcmFormat::S16);
		let mut state = decoder.create_state(&params(2));

		// 4 bytes make one stereo sample frame; feed 3 + 5 bytes
		assert!(frames(decoder.decode(&mut state, packet(&[1, 0, 2])).unwrap()).is_empty());
		let out = frames(decoder.decode(&mut state, packet(&[0, 3, 0, 4, 0])).unwrap());
		assert_eq!(out.len(), 1);
		assert_eq!(out[0].data, vec![1, 0, 2, 0, 3, 0, 4, 0]);
		assert_eq!(out[0].nb_samples, 2);
	}

	#[test]
	fn zero_channels_is_an_error_not_a_panic() {
		let decoder = PcmDecoder::new(PcmFormat::S16);
		let mut state = decoder.create_state(&params(0));
		assert!(decoder.decode(&mut state, packet(&[0; 8])).is_err());
	}
}
