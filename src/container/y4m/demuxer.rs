use super::header::{MAX_LINE, Y4mFormat};
use crate::Message;
use crate::core::{Demuxer, Metadata, Packet, StreamId, StreamSet, Time};
use crate::io::Io;
use crate::message::Result;

/// Frame data is read in steps of this size, so that a header promising huge
/// frames does not allocate more than the file actually delivers.
const READ_STEP: usize = 1 << 20;
/// Length of the usual frame header, `FRAME\n`.
const FRAME_HEADER_LEN: u64 = 6;

/// Reads raw video from a YUV4MPEG2 stream, one packet per frame.
pub struct Y4mDemuxer {
	io: Box<dyn Io>,
	metadata: Metadata,
	streams: StreamSet,
	format: Y4mFormat,
	frame_size: usize,
	data_start: u64,
	/// Current byte offset in `io`.
	position: u64,
	next_frame: u64,
	/// Frame count estimated from the file size; 0 when the size is unknown.
	frames: u64,
}

impl Y4mDemuxer {
	pub fn new(mut io: Box<dyn Io>) -> Result<Self> {
		let mut position = 0;
		let line =
			read_line(&mut *io, &mut position)?.ok_or(Message::Container("invalid y4m header"))?;
		let format = Y4mFormat::parse(&line)?;
		let frame_size = format.frame_size()?;

		// assumes frame headers without parameters, which is what writers produce
		let frames = io
			.size()
			.map(|size| size.saturating_sub(position) / (FRAME_HEADER_LEN + frame_size as u64))
			.unwrap_or(0);

		let mut stream = format.to_stream()?;
		stream.duration = Some(Time::new(frames, stream.time_base));
		let mut streams = StreamSet::default();
		streams.add(stream);

		Ok(Self {
			io,
			metadata: Metadata::default(),
			streams,
			format,
			frame_size,
			data_start: position,
			position,
			next_frame: 0,
			frames,
		})
	}

	pub fn format(&self) -> &Y4mFormat {
		&self.format
	}

	/// Consumes a frame header; `false` at the end of the stream.
	fn read_frame_header(&mut self) -> Result<bool> {
		let Some(line) = read_line(&mut *self.io, &mut self.position)? else {
			return Ok(false);
		};
		// per-frame parameters only matter for mixed interlacing, which is rejected
		if line != "FRAME" && !line.starts_with("FRAME ") {
			return Err(Message::Container("invalid y4m frame header"));
		}
		Ok(true)
	}
}

impl Demuxer for Y4mDemuxer {
	fn read(&mut self) -> Result<Option<Packet>> {
		if !self.read_frame_header()? {
			return Ok(None);
		}

		let mut data = Vec::new();
		let mut filled = 0;
		while filled < self.frame_size {
			if filled == data.len() {
				data.resize(self.frame_size.min(filled + READ_STEP), 0);
			}
			let n = self.io.read(&mut data[filled..])?;
			if n == 0 {
				return Err(Message::Container("truncated y4m frame"));
			}
			filled += n;
		}
		self.position += filled as u64;

		let base = self.format.time_base();
		let pts = Some(Time::new(self.next_frame, base));
		self.next_frame += 1;

		Ok(Some(Packet {
			stream_id: StreamId(0),
			data,
			pts,
			dts: pts,
			duration: Some(Time::new(1, base)),
		}))
	}

	/// Moves to the frame shown at `time` seconds, or to the end.
	fn seek(&mut self, time: f64) -> Result<()> {
		if !time.is_finite() || time < 0.0 {
			return Err("invalid seek time".into());
		}
		let base = self.format.time_base();
		// the small bias keeps a frame's own timestamp from rounding down to the one before
		let target = (time * f64::from(base.den) / f64::from(base.num) + 1e-6).floor() as u64;

		// frame headers may differ in length, so walk them from the start
		self.io.seek(self.data_start)?;
		self.position = self.data_start;
		self.next_frame = 0;
		while self.next_frame < target {
			if !self.read_frame_header()? {
				break;
			}
			self.position += self.frame_size as u64;
			self.io.seek(self.position)?;
			self.next_frame += 1;
		}
		Ok(())
	}

	fn duration(&self) -> Time {
		Time::new(self.frames, self.format.time_base())
	}

	fn metadata(&self) -> &Metadata {
		&self.metadata
	}

	fn streams(&self) -> &StreamSet {
		&self.streams
	}
}

/// Reads up to the next newline, which is consumed but not returned.
/// `None` means the stream ended cleanly before the line started.
fn read_line(io: &mut dyn Io, position: &mut u64) -> Result<Option<String>> {
	let mut line = Vec::new();
	let mut byte = [0u8];
	loop {
		if io.read(&mut byte)? == 0 {
			if line.is_empty() {
				return Ok(None);
			}
			return Err(Message::Container("unexpected end of file in y4m header"));
		}
		*position += 1;
		if byte[0] == b'\n' {
			break;
		}
		if line.len() == MAX_LINE {
			return Err(Message::Container("y4m header line is too long"));
		}
		line.push(byte[0]);
	}
	String::from_utf8(line).map(Some).map_err(|_| Message::Container("y4m header is not text"))
}
