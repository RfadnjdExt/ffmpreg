use super::header::Y4mFormat;
use crate::Message;
use crate::core::{Metadata, Muxer, Packet, Stream};
use crate::io::Io;
use crate::message::Result;

/// Writes one raw video stream as YUV4MPEG2.
pub struct Y4mMuxer {
	io: Box<dyn Io>,
	metadata: Metadata,
	/// Set once the header has been written.
	frame_size: Option<usize>,
}

impl Y4mMuxer {
	pub fn new(io: Box<dyn Io>) -> Self {
		Self { io, metadata: Metadata::default(), frame_size: None }
	}
}

impl Muxer for Y4mMuxer {
	/// Y4M has no place for tags, so the metadata is only kept in memory.
	fn set_metadata(&mut self, metadata: Metadata) -> Result<()> {
		self.metadata = metadata;
		Ok(())
	}

	fn metadata(&self) -> &Metadata {
		&self.metadata
	}

	/// Writes the header right away, so a video without frames is still valid.
	fn add(&mut self, stream: &Stream) -> Result<usize> {
		if self.frame_size.is_some() {
			return Err(Message::Container("y4m supports only one stream"));
		}
		let format = Y4mFormat::from_stream(stream)?;
		let frame_size = format.frame_size()?;
		self.io.write_all(format.to_line().as_bytes())?;
		self.io.write_all(b"\n")?;
		self.frame_size = Some(frame_size);
		Ok(0)
	}

	fn write(&mut self, packet: Packet) -> Result<()> {
		let frame_size = self.frame_size.ok_or(Message::Container("y4m stream was not added"))?;
		if packet.data.len() != frame_size {
			return Err(Message::Container("video frame size does not match the y4m header"));
		}
		self.io.write_all(b"FRAME\n")?;
		self.io.write_all(&packet.data)
	}

	fn finish(&mut self) -> Result<()> {
		Ok(())
	}
}
