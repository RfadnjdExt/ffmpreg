use crate::Message;
use crate::codecs::adpcm::{AdpcmFormat, BlockLayout, MS_COEFFICIENTS};
use crate::core::{
	CodecId, Demuxer, Metadata, Packet, Stream, StreamId, StreamSet, Time, TimeBase,
};
use crate::io::Io;
use crate::message::Result;

/// Largest `LIST` chunk whose tags are read.
const MAX_LIST_SIZE: u64 = 1024 * 1024;

pub struct RiffDemuxer {
	io: Box<dyn Io>,
	metadata: Metadata,
	streams: StreamSet,
	data_start: u64,
	size: u64,
	remaining: u64,
	byte_rate: u32,
	block_align: u16,
	adpcm: Option<Blocks>,
}

/// Where reading stands in a block-coded (ADPCM) data chunk.
struct Blocks {
	format: AdpcmFormat,
	channels: u8,
	samples_per_block: u64,
	/// Samples per channel in the whole file.
	total: u64,
	/// First sample of the next block.
	next: u64,
}

impl RiffDemuxer {
	pub fn new(mut io: Box<dyn Io>) -> Result<Self> {
		let mut riff_header = [0u8; 12];
		read_exact(&mut *io, &mut riff_header)?;
		if &riff_header[0..4] != b"RIFF" || &riff_header[8..12] != b"WAVE" {
			return Err(Message::Container("invalid wav header"));
		}

		let mut offset = 12u64;
		let mut metadata = Metadata::default();
		let mut channels = None;
		let mut sample_rate = None;
		let mut byte_rate = None;
		let mut block_align = None;
		let mut bits_per_sample = None;
		let mut codec = None;
		let mut data_start = None;
		let mut size = None;
		let mut declared_samples = None;
		let mut samples_per_block = 0u16;

		loop {
			let mut chunk_header = [0u8; 8];
			if read_exact_or_eof(&mut *io, &mut chunk_header)? == 0 {
				break;
			}
			offset += 8;

			let chunk_id = &chunk_header[0..4];
			let chunk_size = u64::from(le32(&chunk_header, 4)?);
			let padded_size = chunk_size + (chunk_size & 1);

			if chunk_id == b"fmt " {
				// every known variant is far smaller; do not allocate what a bad header claims
				if !(16..=4096).contains(&chunk_size) {
					return Err(Message::Container("invalid wav fmt chunk"));
				}

				let mut fmt = vec![0u8; chunk_size as usize];
				read_exact(&mut *io, &mut fmt)?;
				offset += chunk_size;

				let format_tag = le16(&fmt, 0)?;
				let fmt_channels = le16(&fmt, 2)?;
				let fmt_sample_rate = le32(&fmt, 4)?;
				let fmt_byte_rate = le32(&fmt, 8)?;
				let fmt_block_align = le16(&fmt, 12)?;
				let fmt_bits_per_sample = le16(&fmt, 14)?;

				let resolved_codec = resolve_codec_id(format_tag, fmt_bits_per_sample, &fmt)?;

				if fmt_channels == 0 {
					return Err(Message::Container("invalid wav channel count"));
				}
				if fmt_sample_rate == 0 {
					return Err(Message::Container("invalid wav sample rate"));
				}
				if fmt_block_align == 0 {
					return Err(Message::Container("invalid wav block align"));
				}
				if fmt_byte_rate == 0 {
					return Err(Message::Container("invalid wav byte rate"));
				}

				if let Some(format) = AdpcmFormat::from_codec_id(&resolved_codec.id) {
					samples_per_block = parse_adpcm_extension(format, &fmt)?;
				}

				channels = Some(fmt_channels);
				sample_rate = Some(fmt_sample_rate);
				byte_rate = Some(fmt_byte_rate);
				block_align = Some(fmt_block_align);
				bits_per_sample = Some(fmt_bits_per_sample);
				codec = Some(resolved_codec);

				if padded_size > chunk_size {
					skip_exact(&mut *io, padded_size - chunk_size)?;
					offset += padded_size - chunk_size;
				}
				continue;
			}

			// tags are small; anything bigger is skipped like an unknown chunk
			if chunk_id == b"LIST" && chunk_size <= MAX_LIST_SIZE {
				let mut list = vec![0u8; chunk_size as usize];
				read_exact(&mut *io, &mut list)?;
				offset += chunk_size;

				parse_list_chunk(&list, &mut metadata);

				if padded_size > chunk_size {
					skip_exact(&mut *io, padded_size - chunk_size)?;
					offset += padded_size - chunk_size;
				}
				continue;
			}

			if chunk_id == b"fact" && chunk_size >= 4 {
				let mut count = [0u8; 4];
				read_exact(&mut *io, &mut count)?;
				declared_samples = Some(u64::from(u32::from_le_bytes(count)));
				skip_exact(&mut *io, padded_size - 4)?;
				offset += padded_size;
				continue;
			}

			if chunk_id == b"data" {
				data_start = Some(offset);
				size = Some(chunk_size);
				break;
			}

			skip_exact(&mut *io, padded_size)?;
			offset += padded_size;
		}
		let fmt_err = || Message::Container("wav fmt chunk not found");
		let data_err = || Message::Container("wav data chunk not found");

		let channels = channels.ok_or_else(fmt_err)?;
		let sample_rate = sample_rate.ok_or_else(fmt_err)?;
		let byte_rate = byte_rate.ok_or_else(fmt_err)?;
		let block_align = block_align.ok_or_else(fmt_err)?;
		let bits_per_sample = bits_per_sample.ok_or_else(fmt_err)?;
		let codec = codec.ok_or_else(fmt_err)?;

		let data_start = data_start.ok_or_else(data_err)?;
		let size = size.ok_or_else(data_err)?;

		if bits_per_sample == 0 {
			return Err(Message::Container("invalid wav bits per sample"));
		}

		let channels =
			u8::try_from(channels).map_err(|_| Message::Container("too many wav channels"))?;
		let mut stream = Stream::audio(StreamId(0), sample_rate, channels, codec);

		let adpcm = match AdpcmFormat::from_codec_id(&stream.parameters.codec.id) {
			Some(format) => {
				if !format.supports_channels(channels) {
					return Err(Message::Container("unsupported adpcm channel count"));
				}
				let capacity = format.capacity(usize::from(block_align), channels) as u64;
				if capacity < 2 {
					return Err(Message::Container("invalid wav block align"));
				}
				let per_block = match u64::from(samples_per_block) {
					0 | 1 => capacity.min(u64::from(u16::MAX)),
					declared => declared.min(capacity),
				};
				let layout = BlockLayout { block_align, samples_per_block: per_block as u16 };
				layout.store(&mut stream, format);

				let rest = (size % u64::from(block_align)) as usize;
				let held = size / u64::from(block_align) * per_block
					+ (format.capacity(rest, channels) as u64).min(per_block);
				// `fact` trims the padding of the last block; ignore implausible values
				let total = declared_samples
					.filter(|n| *n <= held && *n > held.saturating_sub(per_block))
					.unwrap_or(held);
				Some(Blocks { format, channels, samples_per_block: per_block, total, next: 0 })
			}
			None => {
				let expected_block_align = u32::from(channels) * u32::from(bits_per_sample.div_ceil(8));
				if u32::from(block_align) != expected_block_align {
					return Err(Message::Container("inconsistent wav block align"));
				}
				if u64::from(byte_rate) != u64::from(sample_rate) * u64::from(expected_block_align) {
					return Err(Message::Container("inconsistent wav byte rate"));
				}
				None
			}
		};

		let mut streams = StreamSet::default();
		streams.add(stream);

		Ok(Self {
			io,
			metadata,
			streams,
			data_start,
			size,
			remaining: size,
			byte_rate,
			block_align,
			adpcm,
		})
	}

	/// ADPCM blocks decode as a unit, so each packet is exactly one of them.
	fn read_block(&mut self) -> Result<Option<Packet>> {
		let Some(blocks) = &mut self.adpcm else { return Ok(None) };
		let mut data = vec![0u8; u64::from(self.block_align).min(self.remaining) as usize];
		let mut filled = 0;
		while filled < data.len() {
			let n = self.io.read(&mut data[filled..])?;
			if n == 0 {
				break;
			}
			filled += n;
		}
		data.truncate(filled);
		self.remaining -= filled as u64;

		let held =
			(blocks.format.capacity(filled, blocks.channels) as u64).min(blocks.samples_per_block);
		let valid = held.min(blocks.total.saturating_sub(blocks.next));
		if valid == 0 {
			return Ok(None);
		}
		let base = self.streams.streams[0].time_base;
		let pts = Some(Time::new(blocks.next, base));
		blocks.next += held;

		Ok(Some(Packet {
			stream_id: StreamId(0),
			data,
			pts,
			dts: pts,
			duration: Some(Time::new(valid, base)),
		}))
	}
}

/// Checks the extra `fmt ` fields of an ADPCM file and returns its samples per block.
fn parse_adpcm_extension(format: AdpcmFormat, fmt: &[u8]) -> Result<u16> {
	let word = |at: usize| {
		fmt
			.get(at..at + 2)
			.map(|b| u16::from_le_bytes([b[0], b[1]]))
			.ok_or(Message::Container("invalid adpcm fmt chunk"))
	};
	if format == AdpcmFormat::Ms {
		if usize::from(word(20)?) != MS_COEFFICIENTS.len() {
			return Err(Message::Container("unsupported ms adpcm coefficients"));
		}
		for (i, (first, second)) in MS_COEFFICIENTS.iter().enumerate() {
			if word(22 + 4 * i)? as i16 != *first || word(24 + 4 * i)? as i16 != *second {
				return Err(Message::Container("unsupported ms adpcm coefficients"));
			}
		}
	}
	word(18)
}

fn parse_list_chunk(list: &[u8], metadata: &mut Metadata) {
	if list.len() < 4 || &list[..4] != b"INFO" {
		return;
	}

	let mut offset = 4usize;
	while offset + 8 <= list.len() {
		let id = &list[offset..offset + 4];
		let Ok(size) = le32(list, offset + 4) else { break };
		let size = size as usize;
		offset += 8;

		if offset + size > list.len() {
			break;
		}

		let value = decode_info_string(&list[offset..offset + size]);
		apply_info_tag(metadata, id, value);

		offset += size + (size & 1);
	}
}

fn decode_info_string(bytes: &[u8]) -> String {
	let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
	String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn apply_info_tag(metadata: &mut Metadata, id: &[u8], value: String) {
	if value.is_empty() {
		return;
	}

	match id {
		b"INAM" => metadata.title = Some(value),
		b"IART" => metadata.artist = Some(value),
		b"IPRD" => metadata.album = Some(value),
		b"ICMT" => metadata.comment = Some(value),
		b"IGNR" => metadata.genre = Some(value),
		b"ICRD" => metadata.date = Some(value),
		b"ITRK" => {
			metadata.track_number = value.parse().ok();
			metadata.raw.insert("ITRK".into(), crate::core::RawValue::String(value));
		}
		_ => {
			let key = String::from_utf8_lossy(id).to_string();
			metadata.raw.insert(key, crate::core::RawValue::String(value));
		}
	}
}

impl Demuxer for RiffDemuxer {
	fn read(&mut self) -> Result<Option<Packet>> {
		if self.remaining == 0 {
			return Ok(None);
		}
		if self.adpcm.is_some() {
			return self.read_block();
		}

		let align = usize::from(self.block_align.max(1));
		let mut size = 4096.min(self.remaining as usize);
		if size > align {
			size -= size % align;
		}
		if size == 0 {
			size = self.remaining as usize;
		}
		let mut data = vec![0u8; size];
		let n = self.io.read(&mut data)?;

		if n == 0 {
			return Ok(None);
		}

		data.truncate(n);
		self.remaining -= n as u64;

		Ok(Some(Packet { stream_id: StreamId(0), data, pts: None, dts: None, duration: None }))
	}

	fn streams(&self) -> &StreamSet {
		&self.streams
	}

	fn metadata(&self) -> &Metadata {
		&self.metadata
	}

	fn seek(&mut self, time: f64) -> Result<()> {
		if !time.is_finite() || time < 0.0 {
			return Err("invalid seek time".into());
		}

		if self.byte_rate == 0 {
			return Err("invalid wav byte rate".into());
		}

		if let Some(blocks) = &mut self.adpcm {
			// block granularity: land on the block that holds the requested sample
			let rate = self.streams.streams[0].time_base.den;
			let sample = (time * f64::from(rate)).floor() as u64;
			let align = u64::from(self.block_align);
			let block = (sample / blocks.samples_per_block).min(self.size / align);
			self.io.seek(self.data_start + block * align)?;
			self.remaining = self.size - block * align;
			blocks.next = block * blocks.samples_per_block;
			return Ok(());
		}

		let raw_offset = (time * self.byte_rate as f64).floor() as u64;
		let align = u64::from(self.block_align.max(1));
		let aligned_offset = (raw_offset / align) * align;
		let clamped_offset = aligned_offset.min(self.size);

		self.io.seek(self.data_start + clamped_offset)?;
		self.remaining = self.size.saturating_sub(clamped_offset);
		Ok(())
	}
	fn duration(&self) -> Time {
		let Some(stream) = self.streams.get(StreamId(0)) else {
			return Time::new(0, TimeBase::new(1, 1));
		};
		let tb = stream.time_base;

		if let Some(blocks) = &self.adpcm {
			return Time::new(blocks.total, tb);
		}
		if self.block_align == 0 {
			return Time::zero(tb);
		}
		let samples = self.size / self.block_align as u64;

		Time::new(samples, tb)
	}
}

fn read_exact(io: &mut dyn Io, mut buf: &mut [u8]) -> Result<()> {
	while !buf.is_empty() {
		let n = io.read(buf)?;
		if n == 0 {
			return Err(Message::Container("unexpected end of file"));
		}
		let (_, rest) = buf.split_at_mut(n);
		buf = rest;
	}
	Ok(())
}

fn read_exact_or_eof(io: &mut dyn Io, mut buf: &mut [u8]) -> Result<usize> {
	let mut total = 0;
	while !buf.is_empty() {
		let n = io.read(buf)?;
		if n == 0 {
			if total == 0 {
				return Ok(0);
			}
			return Err(Message::Container("unexpected end of file"));
		}
		total += n;
		let (_, rest) = buf.split_at_mut(n);
		buf = rest;
	}
	Ok(total)
}

fn skip_exact(io: &mut dyn Io, mut size: u64) -> Result<()> {
	let mut buf = [0u8; 1024];
	while size > 0 {
		let chunk = (buf.len() as u64).min(size) as usize;
		let n = io.read(&mut buf[..chunk])?;
		if n == 0 {
			return Err(Message::Container("unexpected end of file"));
		}
		size -= n as u64;
	}
	Ok(())
}

fn resolve_codec_id(format_tag: u16, bits_per_sample: u16, fmt: &[u8]) -> Result<CodecId> {
	let resolved_tag =
		if format_tag == 0xFFFE { resolve_extensible_subformat(fmt)? } else { format_tag };

	match resolved_tag {
		2 | 0x11 if bits_per_sample != 4 => Err(Message::Container("unsupported wav adpcm bit depth")),
		2 => Ok(CodecId::new("adpcm_ms")),
		0x11 => Ok(CodecId::new("adpcm_ima_wav")),
		1 => match bits_per_sample {
			8 => Ok(CodecId::new("pcm_u8")),
			16 => Ok(CodecId::new("pcm_s16le")),
			24 => Ok(CodecId::new("pcm_s24le")),
			32 => Ok(CodecId::new("pcm_s32le")),
			64 => Ok(CodecId::new("pcm_s64le")),
			_ => Err(Message::Container("unsupported wav pcm bit depth")),
		},
		3 => match bits_per_sample {
			32 => Ok(CodecId::new("pcm_f32le")),
			64 => Ok(CodecId::new("pcm_f64le")),
			_ => Err(Message::Container("unsupported wav float bit depth")),
		},
		6 => Ok(CodecId::new("pcm_alaw")),
		7 => Ok(CodecId::new("pcm_mulaw")),
		_ => Err(Message::Container("unsupported wav format")),
	}
}

/// Little-endian integers from a byte slice, as errors instead of panics when
/// the slice is too short.
fn le16(bytes: &[u8], at: usize) -> Result<u16> {
	let field = bytes.get(at..at + 2).ok_or(Message::Container("truncated wav chunk"))?;
	Ok(u16::from_le_bytes([field[0], field[1]]))
}

fn le32(bytes: &[u8], at: usize) -> Result<u32> {
	let field = bytes.get(at..at + 4).ok_or(Message::Container("truncated wav chunk"))?;
	Ok(u32::from_le_bytes([field[0], field[1], field[2], field[3]]))
}

fn resolve_extensible_subformat(fmt: &[u8]) -> Result<u16> {
	if fmt.len() < 40 {
		return Err(Message::Container("invalid wav extensible chunk"));
	}

	let cb_size = le16(fmt, 16)?;
	if cb_size < 22 {
		return Err(Message::Container("invalid wav extensible size"));
	}

	le16(fmt, 24)
}
