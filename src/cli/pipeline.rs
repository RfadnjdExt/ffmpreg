use super::jobs::{Job, is_url};
use ffmpreg::Message;
use ffmpreg::core::{
	Context, Demuxer, Frame, Muxer, Resolver, Stream, StreamHashMap, StreamKind, Transform,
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
	check_streams(&streams, &transforms, codec)?;

	let resolver = Resolver::new();

	// first pass: transforms such as normalize must see the whole stream before
	// they can process any frame
	if transforms.iter().any(|t| t.needs_analysis()) {
		let mut contexts = contexts(&resolver, &streams)?;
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
	for stream in &streams {
		muxer.add(stream).map_err(msg)?;
	}

	let mut contexts = contexts(&resolver, &streams)?;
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

fn contexts(resolver: &Resolver, streams: &[Stream]) -> Outcome<StreamHashMap> {
	let mut map = StreamHashMap::default();
	for stream in streams {
		let codec = &stream.parameters.codec.id;
		let decoder = resolver.decoder_for(stream).ok_or(format!("no decoder for codec '{codec}'"))?;
		let encoder = resolver.encoder_for(stream).ok_or(format!("no encoder for codec '{codec}'"))?;
		let state_decode = decoder.create_state(&stream.parameters);
		let state_encode = encoder.create_state(&stream.parameters);
		map.insert(
			stream.id,
			Context { stream_id: stream.id, decoder, encoder, state_decode, state_encode },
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

fn check_streams(
	streams: &[Stream],
	transforms: &[Box<dyn Transform>],
	codec: Option<&str>,
) -> Outcome<()> {
	for stream in streams {
		let source = stream.parameters.codec.id.as_str();

		if let Some(requested) = codec
			&& requested != "copy"
			&& requested != source
		{
			return Err(format!(
				"cannot convert '{source}' to '{requested}': codec conversion is not supported yet, \
				 use --codec copy or omit --codec"
			));
		}

		if let Some(first) = transforms.first() {
			// the pass-through decoder labels every audio frame as 16-bit, so transforms
			// are only safe on data that really is 16-bit PCM
			if stream.kind != StreamKind::Audio || source != "pcm_s16le" {
				return Err(format!(
					"transform '{}' needs 16-bit PCM audio (pcm_s16le), but stream {} is {:?} '{source}'",
					first.name(),
					stream.id.0,
					stream.kind
				));
			}
		}
	}
	Ok(())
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
