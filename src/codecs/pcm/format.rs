use crate::core::SampleFormat;

/// The PCM flavours this crate can decode and encode (little-endian only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmFormat {
	U8,
	S16,
	S24,
	S32,
	F32,
	F64,
	ALaw,
	MuLaw,
}

impl PcmFormat {
	pub const ALL: [PcmFormat; 8] = [
		PcmFormat::U8,
		PcmFormat::S16,
		PcmFormat::S24,
		PcmFormat::S32,
		PcmFormat::F32,
		PcmFormat::F64,
		PcmFormat::ALaw,
		PcmFormat::MuLaw,
	];

	pub fn from_codec_id(id: &str) -> Option<Self> {
		match id {
			"pcm_u8" => Some(Self::U8),
			"pcm_s16le" | "pcm_s16" => Some(Self::S16),
			"pcm_s24le" | "pcm_s24" => Some(Self::S24),
			"pcm_s32le" | "pcm_s32" => Some(Self::S32),
			"pcm_f32le" | "pcm_f32" => Some(Self::F32),
			"pcm_f64le" | "pcm_f64" => Some(Self::F64),
			"pcm_alaw" => Some(Self::ALaw),
			"pcm_mulaw" => Some(Self::MuLaw),
			_ => None,
		}
	}

	pub const fn codec_id(self) -> &'static str {
		match self {
			Self::U8 => "pcm_u8",
			Self::S16 => "pcm_s16le",
			Self::S24 => "pcm_s24le",
			Self::S32 => "pcm_s32le",
			Self::F32 => "pcm_f32le",
			Self::F64 => "pcm_f64le",
			Self::ALaw => "pcm_alaw",
			Self::MuLaw => "pcm_mulaw",
		}
	}

	/// Bytes one sample occupies in encoded (packet) form.
	pub const fn bytes_per_sample(self) -> usize {
		match self {
			Self::U8 | Self::ALaw | Self::MuLaw => 1,
			Self::S16 => 2,
			Self::S24 => 3,
			Self::S32 | Self::F32 => 4,
			Self::F64 => 8,
		}
	}

	/// The in-memory sample format decoded frames use for this codec.
	/// 8-bit and G.711 widen to 16-bit and 24-bit widens to 32-bit, both losslessly.
	pub const fn frame_format(self) -> SampleFormat {
		match self {
			Self::U8 | Self::S16 | Self::ALaw | Self::MuLaw => SampleFormat::S16,
			Self::S24 | Self::S32 => SampleFormat::S32,
			Self::F32 => SampleFormat::F32,
			Self::F64 => SampleFormat::F64,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn codec_ids_round_trip() {
		for format in PcmFormat::ALL {
			assert_eq!(PcmFormat::from_codec_id(format.codec_id()), Some(format));
		}
		assert_eq!(PcmFormat::from_codec_id("pcm_s16"), Some(PcmFormat::S16));
		assert_eq!(PcmFormat::from_codec_id("pcm_s64le"), None);
		assert_eq!(PcmFormat::from_codec_id("pcm_s16be"), None);
		assert_eq!(PcmFormat::from_codec_id("adpcm_ima_wav"), None);
	}
}
