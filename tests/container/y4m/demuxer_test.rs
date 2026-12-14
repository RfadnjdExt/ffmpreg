use ffmpreg::container::y4m::Y4mDemuxer;
use ffmpreg::core::{Demuxer, StreamId, StreamKind, TimeBase};
use ffmpreg::io::Io;

/// 4x2 gray video with three frames; the second frame header carries a parameter.
fn gray_video() -> Vec<u8> {
	let mut data = b"YUV4MPEG2 W4 H2 F30000:1001 Ip A1:1 Cmono XCOLORRANGE=FULL\n".to_vec();
	data.extend_from_slice(b"FRAME\naaaaaaaa");
	data.extend_from_slice(b"FRAME Ip\nbbbbbbbb");
	data.extend_from_slice(b"FRAME\ncccccccc");
	data
}

fn open(data: Vec<u8>) -> ffmpreg::Result<Y4mDemuxer> {
	Y4mDemuxer::new(Box::new(CursorIo { data, cursor: 0, max_read: usize::MAX }))
}

#[test]
fn y4m_demuxer_describes_the_video_stream() {
	let demuxer = open(gray_video()).unwrap();
	let stream = demuxer.streams().get(StreamId(0)).unwrap();

	assert_eq!(stream.kind, StreamKind::Video);
	assert_eq!(stream.parameters.codec.id, "rawvideo");
	assert_eq!(stream.parameters.width, Some(4));
	assert_eq!(stream.parameters.height, Some(2));
	assert_eq!(stream.parameters.pixel_format.as_deref(), Some("gray"));
	assert_eq!(stream.time_base, TimeBase::new(1001, 30_000));
	assert_eq!(demuxer.format().extra, ["XCOLORRANGE=FULL"]);
}

#[test]
fn y4m_demuxer_reads_one_packet_per_frame_even_with_short_reads() {
	for max_read in [1, 3, usize::MAX] {
		let io = CursorIo { data: gray_video(), cursor: 0, max_read };
		let mut demuxer = Y4mDemuxer::new(Box::new(io)).unwrap();
		for (index, byte) in [b'a', b'b', b'c'].into_iter().enumerate() {
			let packet = demuxer.read().unwrap().unwrap();
			assert_eq!(packet.data, vec![byte; 8]);
			assert_eq!(packet.pts.unwrap().ticks(), index as u64);
		}
		assert!(demuxer.read().unwrap().is_none());
	}
}

#[test]
fn y4m_demuxer_seeks_by_time() {
	let mut demuxer = open(gray_video()).unwrap();
	let frame = 1001.0 / 30_000.0;

	// every frame's own timestamp lands on that frame, and so does any time within it
	for (time, byte) in [(2.0 * frame, b'c'), (frame, b'b'), (frame * 1.9, b'b'), (0.0, b'a')] {
		demuxer.seek(time).unwrap();
		assert_eq!(demuxer.read().unwrap().unwrap().data, vec![byte; 8], "time {time}");
	}

	demuxer.seek(100.0).unwrap();
	assert!(demuxer.read().unwrap().is_none());
	assert!(demuxer.seek(-1.0).is_err());
	assert!(demuxer.seek(f64::NAN).is_err());
}

#[test]
fn y4m_demuxer_rejects_damaged_input() {
	for header in [
		"",
		"YUV4MPEG",
		"YUV4MPEG2 H2 F30:1\n",
		"YUV4MPEG2 W0 H2\n",
		"YUV4MPEG2 W2 H-2\n",
		"YUV4MPEG2 W2 H2 F30:0\n",
		"YUV4MPEG2 W2 H2 F30\n",
		"YUV4MPEG2 W2 H2 Im\n",
		"YUV4MPEG2 W2 H2 C999\n",
		"YUV4MPEG2 W2 H2",
		"YUV4MPEG2 W4294967295 H4294967295 C444p16\n",
	] {
		assert!(open(header.as_bytes().to_vec()).is_err(), "{header:?}");
	}

	for body in ["FRAME\nabc", "JUNK\nabcdefgh", "FRAME", "FRAMEX\nabcdefgh"] {
		let data = format!("YUV4MPEG2 W4 H2 Cmono\n{body}").into_bytes();
		assert!(open(data).unwrap().read().is_err(), "{body:?}");
	}

	let endless = [b"YUV4MPEG2 W2 H2 X".to_vec(), vec![b'a'; 10_000]].concat();
	assert!(open(endless).is_err());
}

struct CursorIo {
	data: Vec<u8>,
	cursor: usize,
	/// Largest number of bytes one `read` returns.
	max_read: usize,
}

impl Io for CursorIo {
	fn read(&mut self, buf: &mut [u8]) -> ffmpreg::Result<usize> {
		let remaining = self.data.get(self.cursor..).unwrap_or_default();
		let n = remaining.len().min(buf.len()).min(self.max_read);
		buf[..n].copy_from_slice(&remaining[..n]);
		self.cursor += n;
		Ok(n)
	}

	fn seek(&mut self, pos: u64) -> ffmpreg::Result<()> {
		self.cursor = pos as usize;
		Ok(())
	}

	fn write(&mut self, _buf: &[u8]) -> ffmpreg::Result<usize> {
		unreachable!("write is not used in demuxer tests")
	}
}
