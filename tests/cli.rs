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
fn unsupported_codec_conversion_is_reported() {
	let dir = tempfile::tempdir().unwrap();
	let out = dir.path().join("out.wav");

	let result = ffmpreg(&["-i", MONO, "-o", path(&out), "--codec", "pcm_f32le"]);
	assert!(!result.status.success());
	assert!(stderr(&result).contains("not supported yet"), "{}", stderr(&result));
}

#[test]
fn unsupported_container_is_an_error_not_a_panic() {
	let dir = tempfile::tempdir().unwrap();
	let y4m = dir.path().join("in.y4m");
	fs::write(&y4m, b"YUV4MPEG2 W2 H2 F30:1\n").unwrap();

	let result = ffmpreg(&["-i", path(&y4m), "--show"]);
	assert_eq!(result.status.code(), Some(1), "{}", stderr(&result));
	assert!(stderr(&result).contains("not implemented"), "{}", stderr(&result));
}
