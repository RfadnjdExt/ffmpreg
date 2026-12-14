use crate::core::{RawValue, Stream};

/// Block size written when the input does not dictate one; the same as ffmpeg.
const DEFAULT_BLOCK_ALIGN: usize = 1024;
/// Where the block layout of an ADPCM stream travels in `Stream::metadata.raw`.
const LAYOUT_KEY: &str = "wav:adpcm";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdpcmFormat {
	ImaWav,
	Ms,
}

impl AdpcmFormat {
	pub const ALL: [AdpcmFormat; 2] = [AdpcmFormat::ImaWav, AdpcmFormat::Ms];

	pub fn from_codec_id(id: &str) -> Option<Self> {
		match id {
			"adpcm_ima_wav" => Some(Self::ImaWav),
			"adpcm_ms" => Some(Self::Ms),
			_ => None,
		}
	}

	pub const fn codec_id(self) -> &'static str {
		match self {
			Self::ImaWav => "adpcm_ima_wav",
			Self::Ms => "adpcm_ms",
		}
	}

	/// Common decoders only read mono and stereo ADPCM, so neither does this one.
	pub const MAX_CHANNELS: u8 = 2;

	pub const fn supports_channels(self, channels: u8) -> bool {
		channels >= 1 && channels <= Self::MAX_CHANNELS
	}

	/// Bytes of per-channel state at the start of every block.
	pub const fn header_bytes(self, channels: u8) -> usize {
		let per_channel = match self {
			Self::ImaWav => 4,
			Self::Ms => 7,
		};
		per_channel * channels as usize
	}

	/// Samples per channel that a block of `len` bytes holds.
	pub const fn capacity(self, len: usize, channels: u8) -> usize {
		let header = self.header_bytes(channels);
		if channels == 0 || len < header {
			return 0;
		}
		let body = len - header;
		match self {
			// one sample sits in the header; the rest come in groups of 8 per channel
			Self::ImaWav => body / (4 * channels as usize) * 8 + 1,
			// two samples sit in the header
			Self::Ms => body * 2 / channels as usize + 2,
		}
	}
}

/// How a stream is cut into blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockLayout {
	/// Bytes per block.
	pub block_align: u16,
	/// Samples per channel in each block; at most what `block_align` can hold.
	pub samples_per_block: u16,
}

impl BlockLayout {
	pub fn default_for(format: AdpcmFormat, channels: u8) -> Self {
		let block_align = match format {
			// whole groups of 4 bytes per channel
			AdpcmFormat::ImaWav => {
				let group = 4 * usize::from(channels.max(1));
				DEFAULT_BLOCK_ALIGN / group * group
			}
			AdpcmFormat::Ms => DEFAULT_BLOCK_ALIGN,
		};
		Self {
			block_align: block_align as u16,
			samples_per_block: format.capacity(block_align, channels) as u16,
		}
	}

	/// The layout the stream was read with, if it still matches the stream's
	/// codec and channel count, otherwise the default one.
	pub fn for_stream(stream: &Stream, format: AdpcmFormat) -> Self {
		let channels = stream.parameters.channels.unwrap_or(2);
		let stored = match stream.metadata.raw.get(LAYOUT_KEY) {
			Some(RawValue::String(value)) => Self::parse(value, format, channels),
			_ => None,
		};
		stored.unwrap_or_else(|| Self::default_for(format, channels))
	}

	/// Records the layout on `stream`, so that copies keep it.
	pub fn store(self, stream: &mut Stream, format: AdpcmFormat) {
		let channels = stream.parameters.channels.unwrap_or(2);
		let value =
			format!("{} {channels} {} {}", format.codec_id(), self.block_align, self.samples_per_block);
		stream.metadata.raw.insert(LAYOUT_KEY.to_string(), RawValue::String(value));
	}

	fn parse(value: &str, format: AdpcmFormat, channels: u8) -> Option<Self> {
		let mut fields = value.split(' ');
		if fields.next()? != format.codec_id() || fields.next()?.parse() != Ok(channels) {
			return None;
		}
		let block_align: u16 = fields.next()?.parse().ok()?;
		let samples_per_block: u16 = fields.next()?.parse().ok()?;
		let capacity = format.capacity(usize::from(block_align), channels);
		(samples_per_block >= 2 && usize::from(samples_per_block) <= capacity)
			.then_some(Self { block_align, samples_per_block })
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn default_layouts_match_common_writers() {
		let layout = |f, c| {
			let l = BlockLayout::default_for(f, c);
			(l.block_align, l.samples_per_block)
		};
		assert_eq!(layout(AdpcmFormat::ImaWav, 1), (1024, 2041));
		assert_eq!(layout(AdpcmFormat::ImaWav, 2), (1024, 1017));
		assert_eq!(layout(AdpcmFormat::Ms, 1), (1024, 2036));
		assert_eq!(layout(AdpcmFormat::Ms, 2), (1024, 1012));
	}
}
