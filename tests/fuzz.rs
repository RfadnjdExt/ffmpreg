//! Feeds damaged WAV and Y4M files through demuxing, decoding, transforming,
//! encoding, muxing and seeking. Errors are expected; panics and buffers sized
//! by nothing but a header field are not.
//!
//! The mutations are deterministic, so a failure reproduces. Run more of them
//! with `FFMPREG_FUZZ_ITERATIONS=200000 cargo test --release --test fuzz`.

use ffmpreg::codecs::adpcm::AdpcmFormat;
use ffmpreg::container;
use ffmpreg::core::{CodecId, Demuxer, Frame, Hint, Muxer, Resolver, Stream, StreamKind};
use ffmpreg::io::Io;
use ffmpreg::transform::{Chain, Gain, Normalize, Remix, Resample};
use std::panic::{AssertUnwindSafe, catch_unwind};

const DEFAULT_ITERATIONS: u64 = 4_000;
/// The seeds are tiny, so no legitimate step needs a larger read buffer.
const LARGEST_READ: usize = 2 * 1024 * 1024;

#[test]
fn damaged_files_never_panic() {
	let iterations = std::env::var("FFMPREG_FUZZ_ITERATIONS")
		.ok()
		.and_then(|v| v.parse().ok())
		.unwrap_or(DEFAULT_ITERATIONS);
	let seeds = seeds();

	// every seed must itself be valid, or its mutations test nothing
	for (name, seed) in &seeds {
		assert!(exercise(seed, &mut Rng(1)), "seed {name} was not fully processed");
	}

	for iteration in 0..iterations {
		let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (iteration + 1));
		let (name, seed) = &seeds[rng.below(seeds.len())];
		let data = mutate(seed, &mut rng);

		let outcome = catch_unwind(AssertUnwindSafe(|| exercise(&data, &mut rng)));
		assert!(outcome.is_ok(), "iteration {iteration}, seed {name}, input: {data:?}");
	}
}

/// Returns whether the whole input was processed without an error.
fn exercise(data: &[u8], rng: &mut Rng) -> bool {
	let io = MemoryIo { data: data.to_vec(), position: 0 };
	let Ok(mut demuxer) = container::detect(data, Box::new(io)) else {
		return false;
	};
	let _ = demuxer.duration().to_string();
	let _ = demuxer.metadata().to_string();
	let Some(input) = demuxer.streams().iter().next().cloned() else {
		return false;
	};

	let complete = transcode(&mut *demuxer, &input, rng).is_some();

	let time = rng.below(1000) as f64 / 997.0;
	if demuxer.seek(time).is_ok() {
		let _ = demuxer.read();
	}
	complete
}

fn transcode(demuxer: &mut dyn Demuxer, input: &Stream, rng: &mut Rng) -> Option<()> {
	let mut output = input.clone();
	let mut transforms: Vec<Box<dyn ffmpreg::core::Transform>> = Vec::new();
	let extension = match input.kind {
		StreamKind::Video => "y4m",
		_ => "wav",
	};

	if input.kind == StreamKind::Audio {
		let channels = input.parameters.channels?;
		let codecs = ["pcm_u8", "pcm_f64le", "pcm_mulaw", "adpcm_ima_wav", "adpcm_ms"];
		if let Some(codec) = codecs.get(rng.below(codecs.len() + 2)) {
			let fits = AdpcmFormat::from_codec_id(codec).is_none_or(|f| f.supports_channels(channels));
			if fits {
				output.parameters.codec = CodecId::new(codec);
			}
		}
		if rng.below(8) == 0 && channels != 1 {
			transforms.push(Box::new(Remix::new(1)));
			output.parameters.channels = Some(1);
		}
		let rate = input.parameters.sample_rate?;
		// extreme rates are legal but would turn a few samples into gigabytes
		if rng.below(8) == 0 && (4_000..=200_000).contains(&rate) {
			let channels = output.parameters.channels?;
			transforms.push(Box::new(Resample::new(rate, 11_025, channels).ok()?));
			output.parameters.sample_rate = Some(11_025);
		}
		if rng.below(4) == 0 {
			transforms.push(Box::new(Gain::new(3.0)));
			transforms.push(Box::new(Normalize::new(0.9)));
		}
	}

	let resolver = Resolver::new();
	let decoder = resolver.decoder_for(input)?;
	let encoder = resolver.encoder_for(&output)?;
	let mut decode = decoder.create_state(&input.parameters);
	let mut encode = encoder.create_state(&output.parameters);
	let mut chain = Chain::new(transforms);

	let hint = Hint { extension: Some(extension.to_string()), ..Default::default() };
	let mut muxer = container::select_muxer(hint, Box::new(MemoryIo::default())).ok()?;
	muxer.set_metadata(demuxer.metadata().clone()).ok()?;
	muxer.add(&output).ok()?;

	let mut write = |frames: Vec<Frame>, muxer: &mut dyn Muxer| -> Option<()> {
		for frame in frames {
			for packet in encoder.encode(&mut encode, frame).ok()?.value {
				muxer.write(packet).ok()?;
			}
		}
		Some(())
	};

	while let Some(packet) = demuxer.read().ok()? {
		for frame in decoder.decode(&mut decode, packet).ok()?.value {
			let frames = chain.apply(frame).ok()?;
			write(frames, &mut *muxer)?;
		}
	}
	let frames = chain.flush().ok()?;
	write(frames, &mut *muxer)?;
	for packet in encoder.flush(&mut encode).ok()?.value {
		muxer.write(packet).ok()?;
	}
	muxer.finish().ok()
}

fn mutate(seed: &[u8], rng: &mut Rng) -> Vec<u8> {
	const NUMBERS: [u32; 9] = [0, 1, 2, 3, 0x7FFF, 0xFFFF, 0x7FFF_FFFF, 0xFFFF_FFF0, 0xFFFF_FFFF];
	const TEXT: &[u8] = b"0123456789:- \nWHFICAXYm";

	let mut data = seed.to_vec();
	for _ in 0..=rng.below(6) {
		if data.is_empty() {
			break;
		}
		// headers are at the front: damage them more often than the payload
		let limit = if rng.below(4) == 0 { data.len() } else { data.len().min(96) };
		let at = rng.below(limit);
		match rng.below(7) {
			0 => data[at] = rng.below(256) as u8,
			1 => data[at] ^= 1 << rng.below(8),
			2 => data[at] = TEXT[rng.below(TEXT.len())],
			3 => {
				let number = NUMBERS[rng.below(NUMBERS.len())].to_le_bytes();
				let width = 2 + 2 * rng.below(2);
				for (slot, byte) in data.iter_mut().skip(at).zip(&number[..width]) {
					*slot = *byte;
				}
			}
			4 => data.truncate(at),
			5 => data.insert(at, TEXT[rng.below(TEXT.len())]),
			_ => {
				let end = (at + 1 + rng.below(40)).min(data.len());
				let chunk = data[at..end].to_vec();
				data.splice(at..at, chunk);
			}
		}
	}
	data
}

fn wav(tag: u16, channels: u16, bits: u16, extra: &[u8], data: &[u8]) -> Vec<u8> {
	let rate = 8_000u32;
	let block = channels * bits.div_ceil(8);
	let mut fmt = Vec::new();
	fmt.extend_from_slice(&tag.to_le_bytes());
	fmt.extend_from_slice(&channels.to_le_bytes());
	fmt.extend_from_slice(&rate.to_le_bytes());
	fmt.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
	fmt.extend_from_slice(&block.to_le_bytes());
	fmt.extend_from_slice(&bits.to_le_bytes());
	fmt.extend_from_slice(extra);

	let mut out = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
	out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
	out.extend_from_slice(&fmt);
	out.extend_from_slice(b"LIST\x10\0\0\0INFOINAM\x04\0\0\0abc\0");
	out.extend_from_slice(b"data");
	out.extend_from_slice(&(data.len() as u32).to_le_bytes());
	out.extend_from_slice(data);
	out
}

/// An ADPCM file written by this library.
fn adpcm(codec: &str, channels: u8) -> Vec<u8> {
	let stream = Stream::audio(0.into(), 8_000, channels, CodecId::new(codec));
	let resolver = Resolver::new();
	let encoder = resolver.encoder_for(&stream).expect("adpcm encoder");
	let mut state = encoder.create_state(&stream.parameters);

	let output = SharedIo::default();
	let hint = Hint { extension: Some("wav".into()), ..Default::default() };
	let mut muxer = container::select_muxer(hint, Box::new(output.clone())).expect("wav muxer");
	muxer.add(&stream).expect("adpcm header");

	let samples: Vec<f64> =
		(0..3_000 * usize::from(channels)).map(|i| (i as f64 * 0.1).sin() * 0.5).collect();
	let frame = ffmpreg::core::AudioFrame::from_f64(
		&samples,
		8_000,
		ffmpreg::core::Channels::from_count(channels),
	);
	let mut packets = encoder.encode(&mut state, Frame::Audio(frame)).expect("encode").value;
	packets.extend(encoder.flush(&mut state).expect("flush").value);
	for packet in packets {
		muxer.write(packet).expect("write");
	}
	muxer.finish().expect("finish");
	output.0.lock().expect("lock").data.clone()
}

fn seeds() -> Vec<(&'static str, Vec<u8>)> {
	let ramp: Vec<u8> = (0..960u32).map(|i| (i * 7 % 256) as u8).collect();
	// extensible: 24-bit PCM declared through the sub-format field
	let mut extension = 22u16.to_le_bytes().to_vec();
	extension.extend_from_slice(&[24, 0, 3, 0, 0, 0, 1, 0]);
	extension.extend_from_slice(&[0; 14]);

	let mut y4m = b"YUV4MPEG2 W6 H4 F30000:1001 Ip A1:1 C420jpeg XYSCSS=420JPEG\n".to_vec();
	let mut deep = b"YUV4MPEG2 W5 H3 F0:0 Cmono10\n".to_vec();
	for frame in 0..3 {
		y4m.extend_from_slice(b"FRAME\n");
		y4m.extend_from_slice(&[frame; 36]);
		deep.extend_from_slice(b"FRAME Ip\n");
		deep.extend_from_slice(&[frame; 30]);
	}

	vec![
		("pcm_u8", wav(1, 1, 8, &[], &ramp)),
		("pcm_s16le", wav(1, 2, 16, &[], &ramp)),
		("pcm_f64le", wav(3, 1, 64, &[], &ramp)),
		("pcm_mulaw", wav(7, 2, 8, &[], &ramp)),
		("extensible", wav(0xFFFE, 2, 24, &extension, &ramp)),
		("adpcm_ima_wav", adpcm("adpcm_ima_wav", 2)),
		("adpcm_ms", adpcm("adpcm_ms", 1)),
		("y4m", y4m),
		("y4m_mono10", deep),
	]
}

struct Rng(u64);

impl Rng {
	/// xorshift64
	fn below(&mut self, limit: usize) -> usize {
		self.0 ^= self.0 << 13;
		self.0 ^= self.0 >> 7;
		self.0 ^= self.0 << 17;
		(self.0 % limit.max(1) as u64) as usize
	}
}

#[derive(Default)]
struct MemoryIo {
	data: Vec<u8>,
	position: u64,
}

impl Io for MemoryIo {
	fn read(&mut self, buf: &mut [u8]) -> ffmpreg::Result<usize> {
		assert!(buf.len() <= LARGEST_READ, "read buffer of {} bytes", buf.len());
		let at = usize::try_from(self.position).unwrap_or(usize::MAX);
		let rest = self.data.get(at..).unwrap_or_default();
		let n = rest.len().min(buf.len());
		buf[..n].copy_from_slice(&rest[..n]);
		self.position += n as u64;
		Ok(n)
	}

	fn write(&mut self, buf: &[u8]) -> ffmpreg::Result<usize> {
		let at = self.position as usize;
		if at + buf.len() > self.data.len() {
			self.data.resize(at + buf.len(), 0);
		}
		self.data[at..at + buf.len()].copy_from_slice(buf);
		self.position += buf.len() as u64;
		Ok(buf.len())
	}

	fn seek(&mut self, position: u64) -> ffmpreg::Result<()> {
		self.position = position;
		Ok(())
	}

	fn size(&self) -> ffmpreg::Result<u64> {
		Ok(self.data.len() as u64)
	}
}

#[derive(Clone, Default)]
struct SharedIo(std::sync::Arc<std::sync::Mutex<MemoryIo>>);

impl Io for SharedIo {
	fn read(&mut self, buf: &mut [u8]) -> ffmpreg::Result<usize> {
		self.0.lock().expect("lock").read(buf)
	}

	fn write(&mut self, buf: &[u8]) -> ffmpreg::Result<usize> {
		self.0.lock().expect("lock").write(buf)
	}

	fn seek(&mut self, position: u64) -> ffmpreg::Result<()> {
		self.0.lock().expect("lock").seek(position)
	}

	fn size(&self) -> ffmpreg::Result<u64> {
		self.0.lock().expect("lock").size()
	}
}
