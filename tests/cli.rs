use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const STEREO: &str = "tests/fixtures/wav/wav_stereo_44k_mix_sample.wav";
const MONO: &str = "tests/fixtures/wav/wav_mono_8khz_tone_sample.wav";

fn ffmpreg(args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_ffmpreg")).args(args).output().expect("failed to run ffmpreg")
}

fn path(path: &Path) -> &str {
	path.to_str().expect("utf-8 path")
}

fn stdout(output: &Output) -> String {
	String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
	String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Peak absolute sample of a 16-bit PCM WAV with a canonical 44-byte header or LIST chunk.
fn peak(wav: &Path) -> i32 {
	let bytes = fs::read(wav).unwrap();
	let data = bytes.windows(4).position(|w| w == b"data").expect("data chunk") + 8;
	bytes[data..]
		.chunks_exact(2)
		.map(|c| i32::from(i16::from_le_bytes([c[0], c[1]])).abs())
		.max()
		.unwrap()
}

struct Wav {
	tag: u16,
	channels: u16,
	rate: u32,
	bits: u16,
	data: Vec<u8>,
}

fn write_wav(path: &Path, wav: &Wav) {
	let block = wav.channels * wav.bits.div_ceil(8);
	let mut bytes = Vec::new();
	bytes.extend_from_slice(b"RIFF");
	bytes.extend_from_slice(&(36 + wav.data.len() as u32).to_le_bytes());
	bytes.extend_from_slice(b"WAVEfmt ");
	bytes.extend_from_slice(&16u32.to_le_bytes());
	bytes.extend_from_slice(&wav.tag.to_le_bytes());
	bytes.extend_from_slice(&wav.channels.to_le_bytes());
	bytes.extend_from_slice(&wav.rate.to_le_bytes());
	bytes.extend_from_slice(&(wav.rate * u32::from(block)).to_le_bytes());
	bytes.extend_from_slice(&block.to_le_bytes());
	bytes.extend_from_slice(&wav.bits.to_le_bytes());
	bytes.extend_from_slice(b"data");
	bytes.extend_from_slice(&(wav.data.len() as u32).to_le_bytes());
	bytes.extend_from_slice(&wav.data);
	fs::write(path, bytes).unwrap();
}

fn read_wav(path: &Path) -> Wav {
	let bytes = fs::read(path).unwrap();
	assert_eq!(&bytes[0..4], b"RIFF");
	assert_eq!(&bytes[8..12], b"WAVE");
	let mut offset = 12;
	let (mut tag, mut channels, mut rate, mut bits) = (0, 0, 0, 0);
	while offset + 8 <= bytes.len() {
		let id = &bytes[offset..offset + 4];
		let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
		let body = &bytes[offset + 8..offset + 8 + size];
		if id == b"fmt " {
			tag = u16::from_le_bytes(body[0..2].try_into().unwrap());
			channels = u16::from_le_bytes(body[2..4].try_into().unwrap());
			rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
			bits = u16::from_le_bytes(body[14..16].try_into().unwrap());
		} else if id == b"data" {
			return Wav { tag, channels, rate, bits, data: body.to_vec() };
		}
		offset += 8 + size + (size & 1);
	}
	panic!("no data chunk in {}", path.display());
}

fn s16_wav(samples: &[i16]) -> Wav {
	Wav {
		tag: 1,
		channels: 1,
		rate: 8_000,
		bits: 16,
		data: samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
	}
}

fn convert(input: &Path, output: &Path, codec: &str) {
	let result = ffmpreg(&["-i", path(input), "-o", path(output), "--codec", codec]);
	assert!(result.status.success(), "--codec {codec}: {}", stderr(&result));
}

#[test]
fn transcode_copies_wav_byte_for_byte() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result = ffmpreg(&["-i", STEREO, "-o", path(&out)]);
	assert!(result.status.success(), "{}", stderr(&result));
	assert_eq!(fs::read(STEREO).unwrap(), fs::read(&out).unwrap());
}

#[test]
fn show_prints_frame_metadata() {
	let result = ffmpreg(&["-i", STEREO, "--show"]);
	assert!(result.status.success(), "{}", stderr(&result));
	let text = stdout(&result);
	assert!(text.contains("Stream 0: audio, pcm_s16le, 44100 Hz, 2 ch"), "{text}");
	assert!(text.contains("Frame 0: pts=0, samples=1024, channels=2, rate=44100"), "{text}");
	assert!(text.contains("Frame 1: pts=1024, samples=1024"), "{text}");
}

#[test]
fn show_json_is_valid() {
	let result = ffmpreg(&["-i", MONO, "--show", "--json"]);
	assert!(result.status.success(), "{}", stderr(&result));
	let value: serde_json::Value = serde_json::from_str(&stdout(&result)).unwrap();
	assert_eq!(value["streams"][0]["codec"], "pcm_s16le");
	assert_eq!(value["frames"][0]["rate"], 8000);
	assert_eq!(value["frames"][1]["pts"], value["frames"][0]["samples"]);
}

#[test]
fn normalize_reaches_target_peak() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("norm.wav");

	let result = ffmpreg(&["-i", STEREO, "-o", path(&out), "--apply", "normalize=0.5"]);
	assert!(result.status.success(), "{}", stderr(&result));
	let peak = peak(&out);
	assert!((peak - 16_383).abs() <= 1, "peak was {peak}");
}

#[test]
fn gain_then_normalize_apply_in_order() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("chain.wav");

	let result =
		ffmpreg(&["-i", STEREO, "-o", path(&out), "--apply", "gain=0.25", "--apply", "normalize=0.9"]);
	assert!(result.status.success(), "{}", stderr(&result));
	let peak = peak(&out);
	assert!((peak - 29_490).abs() <= 1, "peak was {peak}");
}

#[test]
fn glob_batch_writes_every_match_into_directory() {
	let dir = tempfile::tempdir().unwrap();
	let out: PathBuf = dir.path().join("batch");

	let result = ffmpreg(&["-i", "tests/fixtures/wav/*.wav", "-o", path(&out)]);
	assert!(result.status.success(), "{}", stderr(&result));

	let mut names: Vec<_> = fs::read_dir(&out)
		.unwrap()
		.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
		.collect();
	names.sort();
	assert_eq!(names.len(), 4, "{names:?}");
	assert!(names.iter().all(|n| n.ends_with(".wav") && !n.starts_with('.')));
}

#[test]
fn refuses_to_overwrite_input() {
	let dir = tempfile::tempdir().unwrap();
	let copy = dir.path().join("same.wav");
	fs::copy(MONO, &copy).unwrap();

	let result = ffmpreg(&["-i", path(&copy), "-o", path(&copy), "--apply", "gain=2"]);
	assert!(!result.status.success());
	assert!(stderr(&result).contains("overwrite the input"), "{}", stderr(&result));
	assert_eq!(fs::read(MONO).unwrap(), fs::read(&copy).unwrap());
}

#[test]
fn failure_leaves_no_partial_output() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result = ffmpreg(&["-i", STEREO, "-o", path(&out), "--apply", "echo=1"]);
	assert!(!result.status.success());
	assert!(stderr(&result).contains("unknown transform"), "{}", stderr(&result));
	assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn unsupported_container_is_an_error_not_a_panic() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("in.mp4");
	fs::write(&input, b"\0\0\0\x18ftypmp42").unwrap();

	let result = ffmpreg(&["-i", path(&input), "--show"]);
	assert_eq!(result.status.code(), Some(1), "{}", stderr(&result));
	assert!(stderr(&result).contains("unsupported container"), "{}", stderr(&result));
}

/// 4x2 4:2:0 video (12 bytes per frame) at 30 fps.
fn small_video(frames: u8) -> Vec<u8> {
	let mut data = b"YUV4MPEG2 W4 H2 F30:1 Ip A1:1 C420mpeg2 XYSCSS=420MPEG2\n".to_vec();
	for frame in 0..frames {
		data.extend_from_slice(b"FRAME\n");
		data.extend_from_slice(&[frame; 12]);
	}
	data
}

#[test]
fn y4m_copy_is_byte_identical() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("in.y4m");
	let out = dir.path().join("out.y4m");

	// a video without any frame still gets its header
	for frames in [3, 0] {
		fs::write(&input, small_video(frames)).unwrap();
		let result = ffmpreg(&["-i", path(&input), "-o", path(&out)]);
		assert!(result.status.success(), "{}", stderr(&result));
		assert_eq!(fs::read(&out).unwrap(), small_video(frames));
	}
}

#[test]
fn y4m_show_lists_the_stream_and_every_frame() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("in.y4m");
	fs::write(&input, small_video(3)).unwrap();

	let result = ffmpreg(&["-i", path(&input), "--show"]);
	assert!(result.status.success(), "{}", stderr(&result));
	let text = stdout(&result);
	assert!(text.contains("Stream 0: video, rawvideo, yuv420p, 4x2, 30 fps"), "{text}");
	assert!(text.contains("Frame 2: pts=2, width=4, height=2"), "{text}");

	let result = ffmpreg(&["-i", path(&input), "--show", "--json"]);
	let document: serde_json::Value = serde_json::from_str(&stdout(&result)).unwrap();
	assert_eq!(document["streams"][0]["pixel_format"], "yuv420p");
	assert_eq!(document["streams"][0]["frame_rate"], "30/1");
	assert_eq!(document["frames"].as_array().unwrap().len(), 3);
	assert!((document["duration_seconds"].as_f64().unwrap() - 0.1).abs() < 1e-9);
}

#[test]
fn video_rejects_audio_options_and_audio_containers() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("in.y4m");
	fs::write(&input, small_video(1)).unwrap();
	let out = dir.path().join("out.y4m");
	let wav = dir.path().join("out.wav");

	for (args, expected) in [
		(vec!["-o", path(&out), "--apply", "gain=2"], "only apply to audio"),
		(vec!["-o", path(&out), "--rate", "8000"], "only apply to audio"),
		(vec!["-o", path(&out), "--channels", "1"], "only apply to audio"),
		(vec!["-o", path(&out), "--codec", "pcm_s16le"], "only apply to audio"),
		(vec!["-o", path(&wav)], "only supports audio"),
	] {
		let mut command = vec!["-i", path(&input)];
		command.extend(args.iter());
		let result = ffmpreg(&command);
		assert!(!result.status.success(), "{args:?}");
		assert!(stderr(&result).contains(expected), "{args:?}: {}", stderr(&result));
	}

	let result = ffmpreg(&["-i", MONO, "-o", path(&out)]);
	assert!(stderr(&result).contains("only supports video"), "{}", stderr(&result));

	// nothing but the input is left
	assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn truncated_video_fails_without_leaving_output() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("in.y4m");
	let mut data = small_video(2);
	data.pop();
	fs::write(&input, data).unwrap();

	let result = ffmpreg(&["-i", path(&input), "-o", path(&dir.path().join("out.y4m"))]);
	assert!(stderr(&result).contains("truncated"), "{}", stderr(&result));
	assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn s16_survives_a_round_trip_through_wider_formats() {
	let dir = tempfile::tempdir().unwrap();
	let original = dir.path().join("orig.wav");
	let samples: Vec<i16> = (i16::MIN..=i16::MAX).step_by(11).collect();
	write_wav(&original, &s16_wav(&samples));

	for (codec, tag, bits) in
		[("pcm_s24le", 1, 24), ("pcm_s32le", 1, 32), ("pcm_f32le", 3, 32), ("pcm_f64le", 3, 64)]
	{
		let wide = dir.path().join(format!("{codec}.wav"));
		let back = dir.path().join(format!("{codec}_back.wav"));
		convert(&original, &wide, codec);

		let header = read_wav(&wide);
		assert_eq!((header.tag, header.bits), (tag, bits), "{codec}");
		assert_eq!(header.data.len(), samples.len() * usize::from(bits / 8), "{codec}");

		convert(&wide, &back, "pcm_s16le");
		assert_eq!(fs::read(&original).unwrap(), fs::read(&back).unwrap(), "{codec} round trip");
	}
}

#[test]
fn eight_bit_round_trips_through_sixteen_bit() {
	let dir = tempfile::tempdir().unwrap();
	let original = dir.path().join("u8.wav");
	let all: Vec<u8> = (0..=255).collect();
	write_wav(&original, &Wav { tag: 1, channels: 1, rate: 8_000, bits: 8, data: all.clone() });

	let wide = dir.path().join("s16.wav");
	let back = dir.path().join("back.wav");
	convert(&original, &wide, "pcm_s16le");
	let wide_wav = read_wav(&wide);
	assert_eq!(wide_wav.bits, 16);
	assert_eq!(wide_wav.data.len(), 512);
	// 0x80 is silence in u8 and must stay silence in s16
	assert_eq!(&wide_wav.data[256..258], &[0, 0]);

	convert(&wide, &back, "pcm_u8");
	assert_eq!(read_wav(&back).data, all);
}

#[test]
fn transforms_work_on_24_bit_audio() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("s24.wav");
	let out = dir.path().join("out.wav");
	let values = [1_000_000i32, -2_000_000, 0, 4_000_000];
	let data = values.iter().flat_map(|v| v.to_le_bytes()[..3].to_vec()).collect();
	write_wav(&input, &Wav { tag: 1, channels: 1, rate: 8_000, bits: 24, data });

	let result = ffmpreg(&["-i", path(&input), "-o", path(&out), "--apply", "gain=0.5"]);
	assert!(result.status.success(), "{}", stderr(&result));

	let wav = read_wav(&out);
	assert_eq!(wav.bits, 24, "codec must stay 24-bit");
	let got: Vec<i32> =
		wav.data.chunks_exact(3).map(|c| i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8).collect();
	assert_eq!(got, vec![500_000, -1_000_000, 0, 2_000_000]);
}

#[test]
fn normalize_works_on_float_audio() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("f32.wav");
	let out = dir.path().join("out.wav");
	let data = [0.1f32, -0.2, 0.05].iter().flat_map(|v| v.to_le_bytes()).collect();
	write_wav(&input, &Wav { tag: 3, channels: 1, rate: 8_000, bits: 32, data });

	let result = ffmpreg(&["-i", path(&input), "-o", path(&out), "--apply", "normalize=0.5"]);
	assert!(result.status.success(), "{}", stderr(&result));

	let wav = read_wav(&out);
	assert_eq!((wav.tag, wav.bits), (3, 32));
	let got: Vec<f32> =
		wav.data.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
	for (value, expected) in got.iter().zip([0.25f32, -0.5, 0.125]) {
		assert!((value - expected).abs() < 1e-6, "{got:?}");
	}
}

#[test]
fn conversion_and_transform_combine() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result =
		ffmpreg(&["-i", STEREO, "-o", path(&out), "--codec", "pcm_f32le", "--apply", "normalize=0.5"]);
	assert!(result.status.success(), "{}", stderr(&result));

	let wav = read_wav(&out);
	assert_eq!((wav.tag, wav.bits, wav.channels, wav.rate), (3, 32, 2, 44_100));
	let peak = wav
		.data
		.chunks_exact(4)
		.map(|c| f32::from_le_bytes(c.try_into().unwrap()).abs())
		.fold(0.0f32, f32::max);
	assert!((peak - 0.5).abs() < 1e-4, "peak was {peak}");
}

#[test]
fn g711_converts_and_copies() {
	let dir = tempfile::tempdir().unwrap();
	let original = dir.path().join("orig.wav");
	let samples: Vec<i16> = (i16::MIN..=i16::MAX).step_by(97).collect();
	write_wav(&original, &s16_wav(&samples));

	for (codec, tag) in [("pcm_alaw", 6), ("pcm_mulaw", 7)] {
		let encoded = dir.path().join(format!("{codec}.wav"));
		convert(&original, &encoded, codec);
		let wav = read_wav(&encoded);
		assert_eq!((wav.tag, wav.bits), (tag, 8), "{codec}");
		assert_eq!(wav.data.len(), samples.len());

		// decoding gives back something close to the input (G.711 is lossy by design)
		let decoded = dir.path().join(format!("{codec}_s16.wav"));
		convert(&encoded, &decoded, "pcm_s16le");
		let back: Vec<i16> =
			read_wav(&decoded).data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
		assert_eq!(back.len(), samples.len());
		for (a, b) in samples.iter().zip(&back) {
			let allowed = i32::from(*a).abs() / 16 + 300;
			assert!((i32::from(*a) - i32::from(*b)).abs() <= allowed, "{codec}: {a} -> {b}");
		}
	}
}

#[test]
fn copy_mode_keeps_g711_bytes_untouched() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("mulaw.wav");
	let out = dir.path().join("out.wav");
	// 0x7F ("negative zero") would normalize to 0xFF if the data were decoded and re-encoded
	let all: Vec<u8> = (0..=255).collect();
	write_wav(&input, &Wav { tag: 7, channels: 1, rate: 8_000, bits: 8, data: all.clone() });

	for args in [vec![], vec!["--codec", "copy"], vec!["--codec", "pcm_mulaw"]] {
		let mut command = vec!["-i", path(&input), "-o", path(&out)];
		command.extend(args.iter());
		let result = ffmpreg(&command);
		assert!(result.status.success(), "{args:?}: {}", stderr(&result));
		assert_eq!(read_wav(&out).data, all, "{args:?}");
	}
}

#[test]
fn show_reports_real_sample_counts_for_every_format() {
	let dir = tempfile::tempdir().unwrap();
	let original = dir.path().join("orig.wav");
	let samples = vec![0i16; 3000];
	write_wav(&original, &s16_wav(&samples));

	for codec in ["pcm_u8", "pcm_s24le", "pcm_f32le", "pcm_alaw"] {
		let converted = dir.path().join(format!("{codec}.wav"));
		convert(&original, &converted, codec);

		let result = ffmpreg(&["-i", path(&converted), "--show", "--json"]);
		assert!(result.status.success(), "{codec}: {}", stderr(&result));
		let value: serde_json::Value = serde_json::from_str(&stdout(&result)).unwrap();
		let total: u64 =
			value["frames"].as_array().unwrap().iter().map(|f| f["samples"].as_u64().unwrap()).sum();
		assert_eq!(total, 3000, "{codec}");
	}
}

#[test]
fn unknown_codec_name_is_rejected_with_the_list() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result = ffmpreg(&["-i", MONO, "-o", path(&out), "--codec", "mp3"]);
	assert!(!result.status.success());
	let message = stderr(&result);
	assert!(
		message.contains("unsupported codec 'mp3'") && message.contains("pcm_f32le"),
		"{message}"
	);
	assert!(!out.exists());
}

fn sine_wav(freq: f64, rate: u32, seconds: u32, amplitude: f64) -> Wav {
	let samples: Vec<i16> = (0..rate * seconds)
		.map(|i| {
			let t = f64::from(i) / f64::from(rate);
			(amplitude * (2.0 * std::f64::consts::PI * freq * t).sin()).round() as i16
		})
		.collect();
	Wav { rate, ..s16_wav(&samples) }
}

fn s16_samples(wav: &Wav) -> Vec<i16> {
	wav.data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
}

#[test]
fn rate_changes_header_and_length() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result = ffmpreg(&["-i", STEREO, "-o", path(&out), "--rate", "16000"]);
	assert!(result.status.success(), "{}", stderr(&result));

	let wav = read_wav(&out);
	assert_eq!((wav.rate, wav.channels, wav.bits), (16_000, 2, 16));
	// 3 seconds of stereo 16-bit audio
	assert_eq!(wav.data.len(), 48_000 * 4);

	let shown = ffmpreg(&["-i", path(&out), "--show"]);
	assert!(stdout(&shown).contains("16000 Hz, 2 ch"), "{}", stdout(&shown));
}

#[test]
fn rate_conversion_preserves_a_sine() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("sine.wav");
	let out = dir.path().join("out.wav");
	write_wav(&input, &sine_wav(1_000.0, 44_100, 2, 16_000.0));

	let result = ffmpreg(&["-i", path(&input), "-o", path(&out), "--rate", "48000"]);
	assert!(result.status.success(), "{}", stderr(&result));

	let wav = read_wav(&out);
	assert_eq!(wav.rate, 48_000);
	let samples = s16_samples(&wav);
	assert_eq!(samples.len(), 96_000);

	// compare with the exact 1 kHz sine at the new rate, away from the edges
	let worst = samples[2_000..samples.len() - 2_000]
		.iter()
		.enumerate()
		.map(|(i, s)| {
			let t = (i + 2_000) as f64 / 48_000.0;
			let expected = 16_000.0 * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin();
			(f64::from(*s) - expected).abs()
		})
		.fold(0.0, f64::max);
	assert!(worst <= 3.0, "worst deviation {worst} LSB");
}

#[test]
fn channels_mix_to_mono_and_back() {
	let dir = tempfile::tempdir().unwrap();
	let input = dir.path().join("stereo.wav");
	let mono = dir.path().join("mono.wav");
	let stereo_again = dir.path().join("again.wav");
	let data = [1000i16, 3000, -2000, 0, 5, 6].iter().flat_map(|s| s.to_le_bytes()).collect();
	write_wav(&input, &Wav { tag: 1, channels: 2, rate: 8_000, bits: 16, data });

	let result = ffmpreg(&["-i", path(&input), "-o", path(&mono), "--channels", "1"]);
	assert!(result.status.success(), "{}", stderr(&result));
	let wav = read_wav(&mono);
	assert_eq!(wav.channels, 1);
	assert_eq!(s16_samples(&wav), vec![2000, -1000, 6]); // (5 + 6) / 2 = 5.5 rounds away from zero

	let result = ffmpreg(&["-i", path(&mono), "-o", path(&stereo_again), "--channels", "2"]);
	assert!(result.status.success(), "{}", stderr(&result));
	let wav = read_wav(&stereo_again);
	assert_eq!(wav.channels, 2);
	assert_eq!(s16_samples(&wav), vec![2000, 2000, -1000, -1000, 6, 6]);
}

#[test]
fn rate_channels_codec_and_normalize_combine() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result = ffmpreg(&[
		"-i",
		STEREO,
		"-o",
		path(&out),
		"--rate",
		"8000",
		"--channels",
		"1",
		"--codec",
		"pcm_f32le",
		"--apply",
		"normalize=0.5",
	]);
	assert!(result.status.success(), "{}", stderr(&result));

	let wav = read_wav(&out);
	assert_eq!((wav.tag, wav.bits, wav.channels, wav.rate), (3, 32, 1, 8_000));
	assert_eq!(wav.data.len(), 24_000 * 4);
	let peak = wav
		.data
		.chunks_exact(4)
		.map(|c| f32::from_le_bytes(c.try_into().unwrap()).abs())
		.fold(0.0f32, f32::max);
	assert!((peak - 0.5).abs() < 1e-4, "peak was {peak}");
}

#[test]
fn telephony_conversion_to_mulaw_8k_mono() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("phone.wav");

	let result = ffmpreg(&[
		"-i",
		STEREO,
		"-o",
		path(&out),
		"--rate",
		"8000",
		"--channels",
		"1",
		"--codec",
		"pcm_mulaw",
	]);
	assert!(result.status.success(), "{}", stderr(&result));

	let wav = read_wav(&out);
	assert_eq!((wav.tag, wav.bits, wav.channels, wav.rate), (7, 8, 1, 8_000));
	assert_eq!(wav.data.len(), 24_000);
}

#[test]
fn unchanged_rate_and_channels_still_copy_byte_for_byte() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result = ffmpreg(&["-i", STEREO, "-o", path(&out), "--rate", "44100", "--channels", "2"]);
	assert!(result.status.success(), "{}", stderr(&result));
	assert_eq!(fs::read(STEREO).unwrap(), fs::read(&out).unwrap());
}

#[test]
fn impossible_rate_and_channel_requests_fail_cleanly() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	for (args, expected) in [
		(vec!["--rate", "44123"], "too complex"),
		(vec!["--rate", "0"], "greater than zero"),
		(vec!["--channels", "0"], "greater than zero"),
		(vec!["--channels", "6"], "to or from mono"),
	] {
		let mut command = vec!["-i", STEREO, "-o", path(&out)];
		command.extend(args.iter());
		let result = ffmpreg(&command);
		assert!(!result.status.success(), "{args:?}");
		assert!(stderr(&result).contains(expected), "{args:?}: {}", stderr(&result));
		assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "{args:?} left files behind");
	}
}

#[test]
fn show_cannot_be_combined_with_rate_or_channels() {
	for option in [["--rate", "8000"], ["--channels", "1"]] {
		let mut command = vec!["-i", STEREO, "--show"];
		command.extend(option);
		let result = ffmpreg(&command);
		assert_eq!(result.status.code(), Some(2), "{option:?}");
	}
}

/// A second of stereo 16-bit tone at 8 kHz.
fn tone_wav(path: &Path) -> Vec<i16> {
	let samples: Vec<i16> = (0..16_000)
		.map(|i| (10_000.0 * f64::sin(f64::from(i / 2) * 0.2 + f64::from(i % 2))) as i16)
		.collect();
	let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
	write_wav(path, &Wav { tag: 1, channels: 2, rate: 8_000, bits: 16, data });
	samples
}

/// The value of the `fact` chunk of a WAV file.
fn fact(path: &Path) -> u32 {
	let bytes = fs::read(path).unwrap();
	let at = bytes.windows(4).position(|w| w == b"fact").expect("fact chunk") + 8;
	u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

#[test]
fn adpcm_round_trip_keeps_length_and_signal() {
	let dir = tempfile::tempdir().unwrap();
	let original = dir.path().join("orig.wav");
	let samples = tone_wav(&original);

	for (codec, tag) in [("adpcm_ima_wav", 0x11), ("adpcm_ms", 2)] {
		let packed = dir.path().join(format!("{codec}.wav"));
		let copy = dir.path().join(format!("{codec}_copy.wav"));
		let back = dir.path().join(format!("{codec}_back.wav"));

		let result = ffmpreg(&["-i", path(&original), "-o", path(&packed), "--codec", codec]);
		assert!(result.status.success(), "{}", stderr(&result));
		let encoded = read_wav(&packed);
		assert_eq!((encoded.tag, encoded.bits, encoded.channels), (tag, 4, 2));
		// 8000 samples need 8 blocks; the last one is padded, `fact` says by how much
		assert_eq!(encoded.data.len(), 8 * 1024);
		assert_eq!(fact(&packed), 8000);
		let bytes = fs::read(&packed).unwrap();
		assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8);

		assert!(ffmpreg(&["-i", path(&packed), "-o", path(&copy)]).status.success());
		assert_eq!(fs::read(&copy).unwrap(), bytes);

		let result = ffmpreg(&["-i", path(&packed), "-o", path(&back), "--codec", "pcm_s16le"]);
		assert!(result.status.success(), "{}", stderr(&result));
		let decoded: Vec<i16> =
			read_wav(&back).data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
		assert_eq!(decoded.len(), samples.len(), "{codec}");
		// skip the start, where IMA is still adapting its step size
		let worst = samples[200..].iter().zip(&decoded[200..]).map(|(a, b)| a.abs_diff(*b)).max();
		assert!(worst.unwrap() < 1000, "{codec}: worst error {worst:?}");
	}
}

#[test]
fn adpcm_works_with_transforms_and_resampling() {
	let dir = tempfile::tempdir().unwrap();
	let original = dir.path().join("orig.wav");
	tone_wav(&original);
	let packed = dir.path().join("ima.wav");
	let out = dir.path().join("out.wav");
	let result = ffmpreg(&["-i", path(&original), "-o", path(&packed), "--codec", "adpcm_ima_wav"]);
	assert!(result.status.success(), "{}", stderr(&result));

	// without --codec the output stays ADPCM
	let args = ["-i", path(&packed), "-o", path(&out), "--apply", "normalize"];
	let result = ffmpreg(&args);
	assert!(result.status.success(), "{}", stderr(&result));
	assert_eq!((read_wav(&out).tag, fact(&out)), (0x11, 8000));

	let args = ["-i", path(&packed), "-o", path(&out), "--rate", "16000", "--channels", "1"];
	let result = ffmpreg(&args);
	assert!(result.status.success(), "{}", stderr(&result));
	let wav = read_wav(&out);
	assert_eq!((wav.channels, wav.rate, fact(&out)), (1, 16_000, 16_000));
}

#[test]
fn adpcm_rejects_more_than_two_channels() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");
	let args = ["-i", MONO, "-o", path(&out), "--channels", "6", "--codec", "adpcm_ms"];
	let result = ffmpreg(&args);
	assert!(stderr(&result).contains("at most 2 channels"), "{}", stderr(&result));
	assert!(!out.exists());
}

#[test]
fn empty_audio_still_gets_a_valid_header() {
	let dir = tempfile::tempdir().unwrap();
	let original = dir.path().join("empty.wav");
	write_wav(&original, &s16_wav(&[]));
	let out = dir.path().join("out.wav");

	for codec in ["pcm_s16le", "adpcm_ima_wav"] {
		let result = ffmpreg(&["-i", path(&original), "-o", path(&out), "--codec", codec]);
		assert!(result.status.success(), "{}", stderr(&result));
		let bytes = fs::read(&out).unwrap();
		assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8);
		assert!(ffmpreg(&["-i", path(&out), "--show"]).status.success());
	}
}
