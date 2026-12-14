use ffmpreg::container::riff::demuxer::RiffDemuxer;
use ffmpreg::core::{Demuxer, StreamId};
use ffmpreg::io::Io;

/// Mono IMA ADPCM with 8-byte blocks (9 samples each): two full blocks of which
/// `fact` says only `samples` are audio.
fn ima_wav(samples: u32) -> Vec<u8> {
	let mut data = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
	data.extend_from_slice(&20u32.to_le_bytes());
	for word in [0x11u16, 1] {
		data.extend_from_slice(&word.to_le_bytes());
	}
	for long in [8_000u32, 7_111] {
		data.extend_from_slice(&long.to_le_bytes());
	}
	for word in [8u16, 4, 2, 9] {
		data.extend_from_slice(&word.to_le_bytes());
	}
	data.extend_from_slice(b"fact\x04\0\0\0");
	data.extend_from_slice(&samples.to_le_bytes());
	data.extend_from_slice(b"data\x10\0\0\0");
	data.extend_from_slice(&[1; 8]);
	data.extend_from_slice(&[2; 8]);
	data
}

fn open(data: Vec<u8>) -> ffmpreg::Result<RiffDemuxer> {
	RiffDemuxer::new(Box::new(CursorIo { data, cursor: 0 }))
}

/// First byte, start and length of the next packet.
fn next(demuxer: &mut RiffDemuxer) -> Option<(u8, u64, u64)> {
	let packet = demuxer.read().unwrap()?;
	assert_eq!(packet.data.len(), 8);
	Some((packet.data[0], packet.pts.unwrap().ticks(), packet.duration.unwrap().ticks()))
}

#[test]
fn adpcm_packets_are_blocks_trimmed_by_fact() {
	let mut demuxer = open(ima_wav(12)).unwrap();
	let stream = demuxer.streams().get(StreamId(0)).unwrap();
	assert_eq!(stream.parameters.codec.id, "adpcm_ima_wav");
	assert_eq!(demuxer.duration().ticks(), 12);

	assert_eq!(next(&mut demuxer), Some((1, 0, 9)));
	assert_eq!(next(&mut demuxer), Some((2, 9, 3)));
	assert_eq!(next(&mut demuxer), None);
}

#[test]
fn adpcm_ignores_an_implausible_fact_count() {
	// more than the blocks hold, or cutting more than the last block
	for samples in [0, 5, 19, u32::MAX] {
		assert_eq!(open(ima_wav(samples)).unwrap().duration().ticks(), 18, "{samples}");
	}
}

#[test]
fn adpcm_seeks_to_the_block_holding_a_time() {
	let mut demuxer = open(ima_wav(18)).unwrap();
	for (sample, first) in [(9, Some((2, 9, 9))), (8, Some((1, 0, 9))), (500, None)] {
		demuxer.seek(f64::from(sample) / 8_000.0).unwrap();
		assert_eq!(next(&mut demuxer), first, "sample {sample}");
	}
}

struct CursorIo {
	data: Vec<u8>,
	cursor: usize,
}

impl Io for CursorIo {
	fn read(&mut self, buf: &mut [u8]) -> ffmpreg::Result<usize> {
		let remaining = self.data.get(self.cursor..).unwrap_or_default();
		let n = remaining.len().min(buf.len());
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
