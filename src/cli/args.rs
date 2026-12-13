use clap::Parser;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
	name = "ffmpreg",
	version,
	about = "A Rust-native multimedia toolkit",
	after_help = "Transforms (--apply):\n  gain=<factor>        multiply amplitude, e.g. gain=2.0\n  normalize[=<peak>]   scale to a target peak in (0, 1], default 0.95"
)]
pub struct Args {
	/// Input file, URL or glob pattern (quote globs to expand them here)
	#[arg(short, long, required = true, num_args = 1.., value_name = "INPUT")]
	pub input: Vec<String>,

	/// Output file, or directory when processing several inputs
	#[arg(
		short,
		long,
		value_name = "OUTPUT",
		required_unless_present = "show",
		conflicts_with = "show"
	)]
	pub output: Option<PathBuf>,

	/// Print stream info and per-frame metadata instead of transcoding
	#[arg(long, conflicts_with_all = ["apply", "codec", "rate", "channels"])]
	pub show: bool,

	/// With --show, print machine-readable JSON
	#[arg(long, requires = "show")]
	pub json: bool,

	/// Add a transform to the pipeline; repeatable, applied in order
	#[arg(long, value_name = "TRANSFORM")]
	pub apply: Vec<String>,

	/// Output codec: copy (default), pcm_u8, pcm_s16le, pcm_s24le, pcm_s32le, pcm_f32le, pcm_f64le, pcm_alaw, pcm_mulaw
	#[arg(long, value_name = "CODEC")]
	pub codec: Option<String>,

	/// Convert to this sample rate in Hz (windowed-sinc polyphase resampler)
	#[arg(long, value_name = "HZ", conflicts_with = "show")]
	pub rate: Option<u32>,

	/// Convert to this many channels (to or from mono)
	#[arg(long, value_name = "N", conflicts_with = "show")]
	pub channels: Option<u8>,

	/// Number of files to process in parallel (default: number of CPUs)
	#[arg(short, long, value_name = "N", value_parser = clap::value_parser!(usize))]
	pub jobs: Option<usize>,
}
