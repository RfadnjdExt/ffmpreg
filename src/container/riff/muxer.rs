use crate::Message;
use crate::codecs::adpcm::{AdpcmFormat, BlockLayout, MS_COEFFICIENTS};
use crate::core::{Metadata, Muxer, Packet, Stream, StreamKind};
use crate::io::Io;
use crate::message::Result;

pub struct RiffMuxer {
	io: Box<dyn Io>,
	metadata: Metadata,
	data_size_offset: u64,
	written: u64,
	streamed: bool,
	fact: Option<Fact>,
}

/// The sample count ADPCM files carry in their `fact` chunk.
struct Fact {
	offset: u64,
	samples: u64,
	format: AdpcmFormat,
	channels: u8,
	samples_per_block: u16,
}

impl RiffMuxer {
	pub fn new(io: Box<dyn Io>) -> Self {
		Self {
			io,
			metadata: Metadata::default(),
			data_size_offset: 0,
			written: 0,
			streamed: false,
			fact: None,
		}
	}

	fn write_header(&mut self, stream: &Stream) -> Result<()> {
		let p = &stream.parameters;

		let sample_rate = p.sample_rate.ok_or("missing sample_rate")?;
		let channels = p.channels.ok_or("missing channels")?;
		if let Some(format) = AdpcmFormat::from_codec_id(&p.codec.id) {
			return self.write_adpcm_header(stream, format, sample_rate, channels);
		}
		let (format_tag, bits_per_sample) = wav_format_from_codec(&p.codec.id)?;
		let bytes_per_sample = u32::from(bits_per_sample).div_ceil(8);
		let byte_rate = u64::from(sample_rate) * u64::from(channels) * u64::from(bytes_per_sample);
		let byte_rate =
			u32::try_from(byte_rate).map_err(|_| Message::Container("sample rate is too high"))?;
		let block_align = u16::from(channels) * bits_per_sample.div_ceil(8);

		let info_chunk = build_info_chunk(&self.metadata);

		self.io.write_all(b"RIFF")?;
		self.io.write_all(&0u32.to_le_bytes())?;
		self.io.write_all(b"WAVE")?;
		self.io.write_all(b"fmt ")?;
		self.io.write_all(&(16u32).to_le_bytes())?;
		self.io.write_all(&format_tag.to_le_bytes())?;
		self.io.write_all(&(channels as u16).to_le_bytes())?;
		self.io.write_all(&sample_rate.to_le_bytes())?;
		self.io.write_all(&byte_rate.to_le_bytes())?;
		self.io.write_all(&block_align.to_le_bytes())?;
		self.io.write_all(&bits_per_sample.to_le_bytes())?;
		if let Some(chunk) = info_chunk {
			self.io.write_all(&chunk)?;
		}
		self.io.write_all(b"data")?;
		self.data_size_offset = self.io.size()?;
		self.io.write_all(&0u32.to_le_bytes())?;
		self.streamed = true;

		Ok(())
	}

	fn write_adpcm_header(
		&mut self,
		stream: &Stream,
		format: AdpcmFormat,
		sample_rate: u32,
		channels: u8,
	) -> Result<()> {
		if !format.supports_channels(channels) {
			return Err(Message::Container("unsupported adpcm channel count"));
		}
		let layout = BlockLayout::for_stream(stream, format);
		let byte_rate =
			u64::from(sample_rate) * u64::from(layout.block_align) / u64::from(layout.samples_per_block);
		let byte_rate =
			u32::try_from(byte_rate).map_err(|_| Message::Container("sample rate is too high"))?;

		let mut fmt = Vec::new();
		let tag: u16 = match format {
			AdpcmFormat::ImaWav => 0x11,
			AdpcmFormat::Ms => 2,
		};
		fmt.extend_from_slice(&tag.to_le_bytes());
		fmt.extend_from_slice(&u16::from(channels).to_le_bytes());
		fmt.extend_from_slice(&sample_rate.to_le_bytes());
		fmt.extend_from_slice(&byte_rate.to_le_bytes());
		fmt.extend_from_slice(&layout.block_align.to_le_bytes());
		fmt.extend_from_slice(&4u16.to_le_bytes());
		let extra_len: u16 = match format {
			AdpcmFormat::ImaWav => 2,
			AdpcmFormat::Ms => 32,
		};
		fmt.extend_from_slice(&extra_len.to_le_bytes());
		fmt.extend_from_slice(&layout.samples_per_block.to_le_bytes());
		if format == AdpcmFormat::Ms {
			fmt.extend_from_slice(&(MS_COEFFICIENTS.len() as u16).to_le_bytes());
			for (first, second) in MS_COEFFICIENTS {
				fmt.extend_from_slice(&first.to_le_bytes());
				fmt.extend_from_slice(&second.to_le_bytes());
			}
		}

		let info_chunk = build_info_chunk(&self.metadata);

		self.io.write_all(b"RIFF")?;
		self.io.write_all(&0u32.to_le_bytes())?;
		self.io.write_all(b"WAVEfmt ")?;
		self.io.write_all(&(fmt.len() as u32).to_le_bytes())?;
		self.io.write_all(&fmt)?;
		self.io.write_all(b"fact")?;
		self.io.write_all(&4u32.to_le_bytes())?;
		let fact_offset = self.io.size()?;
		self.io.write_all(&0u32.to_le_bytes())?;
		if let Some(chunk) = info_chunk {
			self.io.write_all(&chunk)?;
		}
		self.io.write_all(b"data")?;
		self.data_size_offset = self.io.size()?;
		self.io.write_all(&0u32.to_le_bytes())?;
		self.streamed = true;
		self.fact = Some(Fact {
			offset: fact_offset,
			samples: 0,
			format,
			channels,
			samples_per_block: layout.samples_per_block,
		});

		Ok(())
	}

	fn finalize(&mut self) -> Result<()> {
		// everything after the RIFF size field, including any LIST or fact chunk
		let file_size = self.data_size_offset + 4 + self.written - 8;

		if let Some(fact) = &self.fact {
			self.io.seek(fact.offset)?;
			self.io.write_all(&(fact.samples as u32).to_le_bytes())?;
		}

		self.io.seek(4)?;
		self.io.write_all(&(file_size as u32).to_le_bytes())?;

		self.io.seek(self.data_size_offset)?;
		self.io.write_all(&(self.written as u32).to_le_bytes())?;

		Ok(())
	}
}

fn build_info_chunk(metadata: &Metadata) -> Option<Vec<u8>> {
	let mut info = Vec::new();

	push_info_entry(&mut info, b"INAM", metadata.title.as_deref());
	push_info_entry(&mut info, b"IART", metadata.artist.as_deref());
	push_info_entry(&mut info, b"IPRD", metadata.album.as_deref());
	push_info_entry(&mut info, b"ICMT", metadata.comment.as_deref());
	push_info_entry(&mut info, b"IGNR", metadata.genre.as_deref());
	push_info_entry(&mut info, b"ICRD", metadata.date.as_deref());

	let track = metadata.track_number.map(|value| value.to_string());
	push_info_entry(&mut info, b"ITRK", track.as_deref());

	if info.is_empty() {
		return None;
	}

	let mut chunk = Vec::new();
	chunk.extend_from_slice(b"LIST");
	chunk.extend_from_slice(&(info.len() as u32 + 4).to_le_bytes());
	chunk.extend_from_slice(b"INFO");
	chunk.extend_from_slice(&info);
	if (info.len() + 4) % 2 != 0 {
		chunk.push(0);
	}
	Some(chunk)
}

fn push_info_entry(out: &mut Vec<u8>, id: &[u8; 4], value: Option<&str>) {
	let Some(value) = value else {
		return;
	};
	if value.is_empty() {
		return;
	}

	let mut bytes = value.as_bytes().to_vec();
	bytes.push(0);

	out.extend_from_slice(id);
	out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
	out.extend_from_slice(&bytes);
	if bytes.len() % 2 != 0 {
		out.push(0);
	}
}

impl Muxer for RiffMuxer {
	fn set_metadata(&mut self, metadata: Metadata) -> Result<()> {
		self.metadata = metadata;
		Ok(())
	}

	fn metadata(&self) -> &Metadata {
		&self.metadata
	}

	fn add(&mut self, stream: &Stream) -> Result<usize> {
		if self.streamed {
			return Err("wav supports only one stream".into());
		}
		if stream.kind != StreamKind::Audio {
			return Err("wav only supports audio streams".into());
		}
		self.write_header(stream)?;
		Ok(0)
	}

	fn write(&mut self, packet: Packet) -> Result<()> {
		// every size in the header is 32-bit; the margin covers the header itself
		let header = self.data_size_offset + 4;
		if header + self.written + packet.data.len() as u64 > u64::from(u32::MAX) {
			return Err(Message::Container("output is too large for wav (4 GiB limit)"));
		}
		self.io.write_all(&packet.data)?;
		self.written += packet.data.len() as u64;
		if let Some(fact) = &mut self.fact {
			// the duration says how much of a block is audio rather than padding
			fact.samples += packet.duration.map(|d| d.ticks()).unwrap_or_else(|| {
				let held = fact.format.capacity(packet.data.len(), fact.channels);
				held.min(usize::from(fact.samples_per_block)) as u64
			});
		}
		Ok(())
	}

	fn finish(&mut self) -> Result<()> {
		self.finalize()
	}
}

fn wav_format_from_codec(codec: &str) -> Result<(u16, u16)> {
	match codec {
		"pcm_u8" => Ok((1, 8)),
		"pcm_s16" | "pcm_s16le" => Ok((1, 16)),
		"pcm_s24" | "pcm_s24le" => Ok((1, 24)),
		"pcm_s32" | "pcm_s32le" => Ok((1, 32)),
		"pcm_f32" | "pcm_f32le" => Ok((3, 32)),
		"pcm_f64" | "pcm_f64le" => Ok((3, 64)),
		"pcm_alaw" => Ok((6, 8)),
		"pcm_mulaw" => Ok((7, 8)),
		_ => Err("unsupported wav codec".into()),
	}
}
