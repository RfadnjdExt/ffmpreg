use ffmpreg::container::y4m::Y4mMuxer;
use ffmpreg::core::{CodecId, Muxer, Packet, Stream, StreamId, TimeBase};
use ffmpreg::io::Io;
use std::sync::{Arc, Mutex};

fn video_stream(pixel_format: &str) -> Stream {
	Stream::video(StreamId(0), 4, 2, pixel_format, CodecId::new("rawvideo"))
}

#[test]
fn y4m_muxer_writes_a_stream_that_did_not_come_from_y4m() {
	let output = SharedIo::default();
	let mut muxer = Y4mMuxer::new(Box::new(output.clone()));

	let mut stream = video_stream("yuv420p10le");
	stream.time_base = TimeBase::new(1001, 24_000);
	muxer.add(&stream).unwrap();
	// 4x2 luma + two 2x1 chroma planes, two bytes per sample
	muxer.write(Packet::new(StreamId(0), vec![b'x'; 24])).unwrap();
	muxer.finish().unwrap();

	let expected =
		[b"YUV4MPEG2 W4 H2 F24000:1001 C420p10\nFRAME\n".to_vec(), vec![b'x'; 24]].concat();
	assert_eq!(output.snapshot(), expected);
}

#[test]
fn y4m_muxer_rejects_what_the_format_cannot_hold() {
	let muxer = || Y4mMuxer::new(Box::new(SharedIo::default()));

	assert!(muxer().add(&Stream::audio(StreamId(0), 8_000, 1, CodecId::new("pcm_s16le"))).is_err());
	assert!(muxer().add(&video_stream("rgb24")).is_err());
	let mut encoded = video_stream("yuv420p");
	encoded.parameters.codec = CodecId::new("h264");
	assert!(muxer().add(&encoded).is_err());

	let mut two = muxer();
	two.add(&video_stream("yuv420p")).unwrap();
	assert!(two.add(&video_stream("yuv420p")).is_err());
	// a 4x2 4:2:0 frame has 12 bytes
	assert!(two.write(Packet::new(StreamId(0), vec![0; 11])).is_err());
	assert!(muxer().write(Packet::new(StreamId(0), vec![0; 12])).is_err());
}

#[derive(Clone, Default)]
struct SharedIo {
	data: Arc<Mutex<Vec<u8>>>,
}

impl SharedIo {
	fn snapshot(&self) -> Vec<u8> {
		self.data.lock().unwrap().clone()
	}
}

impl Io for SharedIo {
	fn read(&mut self, _buf: &mut [u8]) -> ffmpreg::Result<usize> {
		unreachable!("read is not used in muxer tests")
	}

	fn write(&mut self, buf: &[u8]) -> ffmpreg::Result<usize> {
		self.data.lock().unwrap().extend_from_slice(buf);
		Ok(buf.len())
	}
}
