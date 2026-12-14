use crate::codecs::adpcm::{AdpcmDecoder, AdpcmEncoder, AdpcmFormat, BlockLayout};
use crate::codecs::pcm::{PcmDecoder, PcmEncoder, PcmFormat};
use crate::codecs::raw;
use crate::core::{CodecId, Decoder, Demuxer, Encoder, Muxer, Stream, StreamKind};

#[derive(Debug, Clone, Default)]
pub struct Hint {
	pub extension: Option<String>,
	pub mime_type: Option<String>,
	pub codec: Option<CodecId>,
}

pub trait CodecResolver {
	fn decoder_for(&self, stream: &Stream) -> Option<Box<dyn Decoder>>;
	fn encoder_for(&self, stream: &Stream) -> Option<Box<dyn Encoder>>;
}

pub trait ContainerResolver {
	fn demuxer_for(&self, hint: &Hint) -> Option<Box<dyn Demuxer>>;
	fn muxer_for(&self, hint: &Hint) -> Option<Box<dyn Muxer>>;
}

#[derive(Debug, Clone, Default)]
pub struct Resolver;

impl Resolver {
	pub fn new() -> Self {
		Self
	}

	/// PCM, G.711 and ADPCM audio get a real decoder. Anything else falls back to the
	/// pass-through `raw` codec, whose frames only mirror the packet bytes.
	pub fn decoder_for(&self, stream: &Stream) -> Option<Box<dyn Decoder>> {
		if let Some(format) = Self::pcm_format(stream) {
			return Some(Box::new(PcmDecoder::new(format)));
		}
		if let Some(format) = Self::adpcm_format(stream) {
			return Some(Box::new(AdpcmDecoder::new(format)));
		}
		Some(Box::new(raw::decoder::Decoder::new(stream.kind)))
	}

	/// The encoder writes the codec named by `stream.parameters.codec`, so to
	/// convert, pass a copy of the stream with that field changed.
	pub fn encoder_for(&self, stream: &Stream) -> Option<Box<dyn Encoder>> {
		if let Some(format) = Self::pcm_format(stream) {
			return Some(Box::new(PcmEncoder::new(stream.id, format)));
		}
		if let Some(format) = Self::adpcm_format(stream) {
			let layout = BlockLayout::for_stream(stream, format);
			return Some(Box::new(AdpcmEncoder::new(stream.id, format, layout)));
		}
		Some(Box::new(raw::encoder::Encoder::new(stream.id, stream.kind)))
	}

	fn pcm_format(stream: &Stream) -> Option<PcmFormat> {
		if stream.kind != StreamKind::Audio {
			return None;
		}
		PcmFormat::from_codec_id(&stream.parameters.codec.id)
	}

	fn adpcm_format(stream: &Stream) -> Option<AdpcmFormat> {
		if stream.kind != StreamKind::Audio {
			return None;
		}
		AdpcmFormat::from_codec_id(&stream.parameters.codec.id)
	}

	pub fn demuxer_for(&self, _hint: &Hint) -> Option<Box<dyn Demuxer>> {
		None
	}

	pub fn muxer_for(&self, _hint: &Hint) -> Option<Box<dyn Muxer>> {
		None
	}
}
