use super::jobs::{Job, is_url};
use ffmpreg::Message;
use ffmpreg::codecs::adpcm::AdpcmFormat;
use ffmpreg::codecs::{audio_codec, audio_codec_ids};
use ffmpreg::core::{
	CodecId, Context, Demuxer, Frame, Muxer, Resolver, Stream, StreamHashMap, StreamId, StreamKind,
	TimeBase, Transform,
};
use ffmpreg::io::{Input, Output};
use ffmpreg::transform::{self, Chain, Remix, Resample};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

type Outcome<T> = Result<T, String>;

fn msg(error: Message) -> String {
	error.to_string()
}

/// What the command line asks to do with the audio.
#[derive(Clone, Copy)]
pub struct Options<'a> {
	pub specs: &'a [String],
	pub codec: Option<&'a str>,
	pub rate: Option<u32>,
	pub channels: Option<u8>,
}

/// Transcodes one input into one output. The output is written to a temporary
/// sibling first and renamed on success, so a failure never leaves a truncated
/// file behind or destroys an existing output.
pub fn transcode(job: &Job, options: Options) -> Outcome<()> {
	ensure_distinct(&job.input, &job.output)?;

	let temp = temp_path(&job.output);
	let result = run(&job.input, &temp, options);
	match result {
		Ok(()) => fs::rename(&temp, &job.output)
			.map_err(|e| format!("cannot move result to '{}': {e}", job.output.display())),
		Err(error) => {
			let _ = fs::remove_file(&temp);
			Err(error)
		}
	}
}

fn run(input: &str, output: &Path, options: Options) -> Outcome<()> {
	let mut demuxer = Input::open(input).map_err(msg)?;
	let streams: Vec<Stream> = demuxer.streams().iter().cloned().collect();
	if streams.is_empty() {
		return Err("input has no streams".to_string());
	}

	let out_streams = plan_output(&streams, options)?;

	// with nothing to change there is nothing to decode: copy packets as they are
	let copy = options.specs.is_empty()
		&& streams.iter().zip(&out_streams).all(|(a, b)| {
			a.parameters.codec == b.parameters.codec
				&& a.parameters.sample_rate == b.parameters.sample_rate
				&& a.parameters.channels == b.parameters.channels
		});

	let resolver = Resolver::new();

	// one chain per stream: stateful transforms (resampling, normalization) must not
	// share state between streams
	let mut chains: HashMap<StreamId, Chain> = HashMap::new();
	if !copy {
		for (input, output) in streams.iter().zip(&out_streams) {
			chains.insert(input.id, build_chain(input, output, options.specs)?);
		}
	}

	// first pass: transforms such as normalize must see the whole stream before
	// they can process any frame
	if chains.values().any(|chain| chain.needs_analysis()) {
		let mut contexts = contexts(&resolver, &streams, &out_streams)?;
		decode_all(&mut demuxer, &mut contexts, |ctx, frame| {
			chain_for(&mut chains, ctx.stream_id)?.analyze(frame).map_err(msg)
		})?;
		for chain in chains.values_mut() {
			chain.finish_analysis().map_err(msg)?;
		}
		demuxer.seek(0.0).map_err(msg)?;
	}

	let mut muxer = Output::create(output).map_err(msg)?;
	muxer.set_metadata(demuxer.metadata().clone()).map_err(msg)?;
	for stream in &out_streams {
		muxer.add(stream).map_err(msg)?;
	}

	if copy {
		while let Some(packet) = demuxer.read().map_err(msg)? {
			muxer.write(packet).map_err(msg)?;
		}
		return muxer.finish().map_err(msg);
	}

	let mut contexts = contexts(&resolver, &streams, &out_streams)?;
	decode_all(&mut demuxer, &mut contexts, |ctx, frame| {
		let frames = chain_for(&mut chains, ctx.stream_id)?.apply(frame).map_err(msg)?;
		encode_frames(ctx, frames, &mut muxer)
	})?;

	// what stateful transforms still hold, then what the encoders still hold
	for (id, ctx) in contexts.iter_mut() {
		let frames = chain_for(&mut chains, *id)?.flush().map_err(msg)?;
		encode_frames(ctx, frames, &mut muxer)?;

		let flushed = ctx.encoder.flush(&mut ctx.state_encode).map_err(msg)?;
		for packet in flushed.value {
			muxer.write(packet).map_err(msg)?;
		}
	}

	muxer.finish().map_err(msg)
}

fn chain_for(chains: &mut HashMap<StreamId, Chain>, id: StreamId) -> Outcome<&mut Chain> {
	chains.get_mut(&id).ok_or_else(|| format!("no processing chain for stream {}", id.0))
}

fn encode_frames(ctx: &mut Context, frames: Vec<Frame>, muxer: &mut Output) -> Outcome<()> {
	for frame in frames {
		let encoded = ctx.encoder.encode(&mut ctx.state_encode, frame).map_err(msg)?;
		for packet in encoded.value {
			muxer.write(packet).map_err(msg)?;
		}
	}
	Ok(())
}

/// Channel remix and sample-rate conversion first, then the `--apply` transforms,
/// so that gain and normalize act on the signal that is actually written.
fn build_chain(input: &Stream, output: &Stream, specs: &[String]) -> Outcome<Chain> {
	let mut transforms: Vec<Box<dyn Transform>> = Vec::new();

	let in_channels = input.parameters.channels;
	let out_channels = output.parameters.channels;
	if in_channels != out_channels
		&& let Some(target) = out_channels
	{
		transforms.push(Box::new(Remix::new(target)));
	}

	let in_rate = input.parameters.sample_rate;
	let out_rate = output.parameters.sample_rate;
	if in_rate != out_rate
		&& let (Some(from), Some(to), Some(channels)) = (in_rate, out_rate, out_channels)
	{
		transforms.push(Box::new(Resample::new(from, to, channels).map_err(msg)?));
	}

	for spec in specs {
		transforms.push(transform::parse(spec)?);
	}
	Ok(Chain::new(transforms))
}

/// Builds a decoder from each input stream and an encoder from the matching
/// output stream, which may carry a different codec.
fn contexts(resolver: &Resolver, inputs: &[Stream], outputs: &[Stream]) -> Outcome<StreamHashMap> {
	let mut map = StreamHashMap::default();
	for (input, output) in inputs.iter().zip(outputs) {
		let decoder = resolver
			.decoder_for(input)
			.ok_or(format!("no decoder for codec '{}'", input.parameters.codec.id))?;
		let encoder = resolver
			.encoder_for(output)
			.ok_or(format!("no encoder for codec '{}'", output.parameters.codec.id))?;
		let state_decode = decoder.create_state(&input.parameters);
		let state_encode = encoder.create_state(&output.parameters);
		map.insert(
			input.id,
			Context { stream_id: input.id, decoder, encoder, state_decode, state_encode },
		);
	}
	Ok(map)
}

/// Reads every packet, decodes it, flushes the decoders, and hands each frame to `on_frame`.
fn decode_all(
	demuxer: &mut Input,
	contexts: &mut StreamHashMap,
	mut on_frame: impl FnMut(&mut Context, Frame) -> Outcome<()>,
) -> Outcome<()> {
	while let Some(packet) = demuxer.read().map_err(msg)? {
		let ctx = contexts
			.get_mut(&packet.stream_id)
			.ok_or_else(|| format!("packet for unknown stream {}", packet.stream_id.0))?;
		let decoded = ctx.decoder.decode(&mut ctx.state_decode, packet).map_err(msg)?;
		for frame in decoded.value {
			on_frame(ctx, frame)?;
		}
	}

	for ctx in contexts.values_mut() {
		let flushed = ctx.decoder.flush(&mut ctx.state_decode).map_err(msg)?;
		for frame in flushed.value {
			on_frame(ctx, frame)?;
		}
	}
	Ok(())
}

fn codec_list() -> String {
	audio_codec_ids().collect::<Vec<_>>().join(", ")
}

/// Validates the options against the input and returns the streams to write:
/// copies of the inputs, with codec, sample rate and channel count replaced
/// where they convert.
fn plan_output(streams: &[Stream], options: Options) -> Outcome<Vec<Stream>> {
	let target = match options.codec {
		None | Some("copy") => None,
		Some(name) => Some(
			audio_codec(name)
				.ok_or_else(|| format!("unsupported codec '{name}' (available: copy, {})", codec_list()))?,
		),
	};
	if options.rate == Some(0) {
		return Err("--rate must be greater than zero".to_string());
	}
	if options.channels == Some(0) {
		return Err("--channels must be greater than zero".to_string());
	}

	// parse every --apply spec up front so a typo fails before any work is done
	for spec in options.specs {
		transform::parse(spec)?;
	}
	let wants_audio_processing =
		!options.specs.is_empty() || options.rate.is_some() || options.channels.is_some();

	let mut outputs = Vec::with_capacity(streams.len());
	for stream in streams {
		let source = stream.parameters.codec.id.as_str();
		let decodable = audio_codec(source);
		let mut output = stream.clone();

		if (target.is_some() || wants_audio_processing) && stream.kind != StreamKind::Audio {
			return Err(format!(
				"audio options only apply to audio streams, but stream {} is {:?}",
				stream.id.0, stream.kind
			));
		}
		if (target.is_some() || wants_audio_processing) && decodable.is_none() {
			return Err(format!(
				"cannot process stream {} from '{source}': only {} can be decoded",
				stream.id.0,
				codec_list()
			));
		}

		if let Some(target) = target
			&& decodable != Some(target)
		{
			output.parameters.codec = CodecId::new(target);
		}

		if let Some(rate) = options.rate {
			output.parameters.sample_rate = Some(rate);
			output.time_base = TimeBase::new(1, rate);
		}

		if let Some(channels) = options.channels {
			let from = stream.parameters.channels.unwrap_or(0);
			if !Remix::supports(from, channels) {
				return Err(format!(
					"cannot convert {from} channels to {channels}: only conversion to or from mono is supported"
				));
			}
			output.parameters.channels = Some(channels);
		}

		if let Some(format) = AdpcmFormat::from_codec_id(&output.parameters.codec.id) {
			let channels = output.parameters.channels.unwrap_or(0);
			if !format.supports_channels(channels) {
				return Err(format!(
					"{} holds at most {} channels, not {channels}",
					format.codec_id(),
					AdpcmFormat::MAX_CHANNELS
				));
			}
		}

		outputs.push(output);
	}
	Ok(outputs)
}

fn temp_path(output: &Path) -> PathBuf {
	let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
	let name = match output.extension() {
		Some(ext) => format!(".{stem}.part.{}", ext.to_string_lossy()),
		None => format!(".{stem}.part"),
	};
	output.with_file_name(name)
}

/// Refuses to run when the output would overwrite the input.
fn ensure_distinct(input: &str, output: &Path) -> Outcome<()> {
	if is_url(input) {
		return Ok(());
	}
	let Ok(input_abs) = fs::canonicalize(input) else { return Ok(()) };
	let output_abs = match fs::canonicalize(output) {
		Ok(path) => path,
		Err(_) => {
			let parent = match output.parent() {
				Some(p) if !p.as_os_str().is_empty() => p,
				_ => Path::new("."),
			};
			match (fs::canonicalize(parent), output.file_name()) {
				(Ok(parent), Some(name)) => parent.join(name),
				_ => return Ok(()),
			}
		}
	};
	if input_abs == output_abs {
		return Err(format!("output '{}' would overwrite the input file", output.display()));
	}
	Ok(())
}
