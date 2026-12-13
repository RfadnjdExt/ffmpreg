use super::jobs::{Job, is_url};
use ffmpreg::Message;
use ffmpreg::codecs::pcm::PcmFormat;
use ffmpreg::core::{
	CodecId, Context, Demuxer, Frame, Muxer, Resolver, Stream, StreamHashMap, StreamKind, Transform,
};
use ffmpreg::io::{Input, Output};
use ffmpreg::transform;
use std::fs;
use std::path::{Path, PathBuf};

type Outcome<T> = Result<T, String>;

fn msg(error: Message) -> String {
	error.to_string()
}

/// Transcodes one input into one output. The output is written to a temporary
/// sibling first and renamed on success, so a failure never leaves a truncated
/// file behind or destroys an existing output.
pub fn transcode(job: &Job, specs: &[String], codec: Option<&str>) -> Outcome<()> {
	ensure_distinct(&job.input, &job.output)?;

	let temp = temp_path(&job.output);
	let result = run(&job.input, &temp, specs, codec);
	match result {
		Ok(()) => fs::rename(&temp, &job.output)
			.map_err(|e| format!("cannot move result to '{}': {e}", job.output.display())),
		Err(error) => {
			let _ = fs::remove_file(&temp);
			Err(error)
		}
	}
}

fn run(input: &str, output: &Path, specs: &[String], codec: Option<&str>) -> Outcome<()> {
	let mut demuxer = Input::open(input).map_err(msg)?;
	let streams: Vec<Stream> = demuxer.streams().iter().cloned().collect();
	if streams.is_empty() {
		return Err("input has no streams".to_string());
	}

	let mut transforms = specs.iter().map(|s| transform::parse(s)).collect::<Outcome<Vec<_>>>()?;
	let out_streams = plan_output(&streams, &transforms, codec)?;

	// without transforms or a codec change there is nothing to decode: copy packets as they are
	let copy = transforms.is_empty()
		&& streams.iter().zip(&out_streams).all(|(a, b)| a.parameters.codec == b.parameters.codec);

	let resolver = Resolver::new();

	// first pass: transforms such as normalize must see the whole stream before
	// they can process any frame
	if transforms.iter().any(|t| t.needs_analysis()) {
		let mut contexts = contexts(&resolver, &streams, &out_streams)?;
		decode_all(&mut demuxer, &mut contexts, |_, frame| {
			let mut frame = frame;
			for t in transforms.iter_mut() {
				t.analyze(&frame).map_err(msg)?;
				frame = t.apply(frame).map_err(msg)?;
			}
			Ok(())
		})?;
		for t in transforms.iter_mut() {
			t.finish_analysis();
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
		let frame = apply_all(&mut transforms, frame)?;
		let encoded = ctx.encoder.encode(&mut ctx.state_encode, frame).map_err(msg)?;
		for packet in encoded.value {
			muxer.write(packet).map_err(msg)?;
		}
		Ok(())
	})?;

	for ctx in contexts.values_mut() {
		let flushed = ctx.encoder.flush(&mut ctx.state_encode).map_err(msg)?;
		for packet in flushed.value {
			muxer.write(packet).map_err(msg)?;
		}
	}

	muxer.finish().map_err(msg)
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

fn apply_all(transforms: &mut [Box<dyn Transform>], mut frame: Frame) -> Outcome<Frame> {
	for t in transforms.iter_mut() {
		frame = t.apply(frame).map_err(msg)?;
	}
	Ok(frame)
}

fn codec_list() -> String {
	PcmFormat::ALL.iter().map(|f| f.codec_id()).collect::<Vec<_>>().join(", ")
}

/// Validates `--codec` and `--apply` against the input and returns the streams
/// to write: copies of the inputs, with the codec replaced where it converts.
fn plan_output(
	streams: &[Stream],
	transforms: &[Box<dyn Transform>],
	codec: Option<&str>,
) -> Outcome<Vec<Stream>> {
	let target = match codec {
		None | Some("copy") => None,
		Some(name) => Some(
			PcmFormat::from_codec_id(name)
				.ok_or_else(|| format!("unsupported codec '{name}' (available: copy, {})", codec_list()))?,
		),
	};

	let mut outputs = Vec::with_capacity(streams.len());
	for stream in streams {
		let source = stream.parameters.codec.id.as_str();
		let source_pcm = PcmFormat::from_codec_id(source);
		let mut output = stream.clone();

		if let Some(target) = target {
			if stream.kind != StreamKind::Audio {
				return Err(format!(
					"--codec {} only applies to audio, but stream {} is {:?}",
					target.codec_id(),
					stream.id.0,
					stream.kind
				));
			}
			if source_pcm.is_none() {
				return Err(format!(
					"cannot convert stream {} from '{source}': only {} can be decoded",
					stream.id.0,
					codec_list()
				));
			}
			if source_pcm != Some(target) {
				output.parameters.codec = CodecId::new(target.codec_id());
			}
		}

		if let Some(first) = transforms.first()
			&& (stream.kind != StreamKind::Audio || source_pcm.is_none())
		{
			return Err(format!(
				"transform '{}' needs PCM audio ({}), but stream {} is {:?} '{source}'",
				first.name(),
				codec_list(),
				stream.id.0,
				stream.kind
			));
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
