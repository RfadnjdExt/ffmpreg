use ffmpreg::codecs::pcm::PcmFormat;
use ffmpreg::core::{Demuxer, Frame, Resolver, Stream, StreamKind};
use ffmpreg::io::Input;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Writes one line to stdout and exits quietly if the reader went away
/// (for example `ffmpreg --show | head`), instead of panicking on a broken pipe.
pub fn emit(line: &str) {
	use std::io::Write;
	if writeln!(std::io::stdout().lock(), "{line}").is_err() {
		std::process::exit(0);
	}
}

struct FrameInfo {
	index: u64,
	stream: usize,
	pts: u64,
	samples: Option<usize>,
	channels: Option<u8>,
	rate: Option<u32>,
	width: Option<u32>,
	height: Option<u32>,
}

/// Prints stream info followed by one line per decoded frame (text), or a JSON document.
pub fn show(input: &str, json: bool) -> Result<(), String> {
	let mut demuxer = Input::open(input).map_err(|e| e.to_string())?;
	let streams: Vec<Stream> = demuxer.streams().iter().cloned().collect();
	let multiple = streams.len() > 1;

	if !json {
		print_header(input, &demuxer, &streams);
	}

	let resolver = Resolver::new();
	let mut decoders = HashMap::new();
	for stream in &streams {
		let decoder = resolver
			.decoder_for(stream)
			.ok_or_else(|| format!("no decoder for codec '{}'", stream.parameters.codec.id))?;
		let state = decoder.create_state(&stream.parameters);
		decoders.insert(stream.id, (decoder, state));
	}

	let mut counters: HashMap<usize, u64> = HashMap::new();
	let mut running: HashMap<usize, u64> = HashMap::new();
	let mut frames = Vec::new();
	let mut index = 0u64;

	let mut handle = |stream_index: usize, frame: Frame| {
		let stream = streams.iter().find(|s| s.id.0 == stream_index);
		let info = describe(index, stream_index, stream, &frame, &mut running, &mut counters);
		index += 1;
		if json {
			frames.push(info);
		} else {
			print_frame(&info, multiple);
		}
	};

	while let Some(packet) = demuxer.read().map_err(|e| e.to_string())? {
		let id = packet.stream_id;
		let (decoder, state) = decoders.get_mut(&id).ok_or("packet for unknown stream")?;
		let decoded = decoder.decode(state, packet).map_err(|e| e.to_string())?;
		for frame in decoded.value {
			handle(id.0, frame);
		}
	}
	for (id, (decoder, state)) in decoders.iter_mut() {
		let flushed = decoder.flush(state).map_err(|e| e.to_string())?;
		for frame in flushed.value {
			handle(id.0, frame);
		}
	}

	if json {
		print_json(input, &demuxer, &streams, &frames);
	}
	Ok(())
}

fn describe(
	index: u64,
	stream_index: usize,
	stream: Option<&Stream>,
	frame: &Frame,
	running: &mut HashMap<usize, u64>,
	counters: &mut HashMap<usize, u64>,
) -> FrameInfo {
	let channels = stream.and_then(|s| s.parameters.channels);
	let rate = stream.and_then(|s| s.parameters.sample_rate);

	match frame {
		Frame::Audio(audio) => {
			// only the pcm decoder produces frames whose sample count is trustworthy;
			// the pass-through decoder used for other codecs just mirrors the bytes
			let known =
				stream.is_some_and(|s| PcmFormat::from_codec_id(&s.parameters.codec.id).is_some());
			let samples = known.then_some(audio.nb_samples);
			let counter = running.entry(stream_index).or_insert(0);
			let pts = audio.pts.map(|t| t.ticks()).unwrap_or(*counter);
			*counter += samples.unwrap_or(0) as u64;
			FrameInfo {
				index,
				stream: stream_index,
				pts,
				samples,
				channels,
				rate,
				width: None,
				height: None,
			}
		}
		Frame::Video(video) => {
			let counter = counters.entry(stream_index).or_insert(0);
			let pts = video.pts.map(|t| t.ticks()).unwrap_or(*counter);
			*counter += 1;
			FrameInfo {
				index,
				stream: stream_index,
				pts,
				samples: None,
				channels: None,
				rate: None,
				width: Some(video.width),
				height: Some(video.height),
			}
		}
	}
}

fn print_header(input: &str, demuxer: &Input, streams: &[Stream]) {
	emit(&format!("Input: {input}"));
	emit(&format!("Duration: {}", demuxer.duration()));
	for stream in streams {
		emit(&format!("Stream {}: {}", stream.id.0, describe_stream(stream)));
	}
	let metadata = demuxer.metadata().to_string();
	if !metadata.trim().is_empty() {
		emit("Metadata:");
		for line in metadata.lines() {
			emit(&format!("  {line}"));
		}
	}
	emit("");
}

fn describe_stream(stream: &Stream) -> String {
	let p = &stream.parameters;
	let mut parts = vec![format!("{:?}", stream.kind).to_lowercase(), p.codec.id.clone()];
	if let Some(rate) = p.sample_rate {
		parts.push(format!("{rate} Hz"));
	}
	if let Some(channels) = p.channels {
		parts.push(format!("{channels} ch"));
	}
	if let Some(pixel_format) = &p.pixel_format {
		parts.push(pixel_format.clone());
	}
	if let (Some(w), Some(h)) = (p.width, p.height) {
		parts.push(format!("{w}x{h}"));
	}
	if let Some((num, den)) = frame_rate(stream) {
		let fps = format!("{:.3}", f64::from(num) / f64::from(den));
		parts.push(format!("{} fps", fps.trim_end_matches('0').trim_end_matches('.')));
	}
	parts.join(", ")
}

/// Frames per second of a video stream, if the file states it.
fn frame_rate(stream: &Stream) -> Option<(u32, u32)> {
	// y4m records an unstated rate here; the time base then only holds a guess
	if stream.kind != StreamKind::Video || stream.metadata.raw.contains_key("y4m:framerate") {
		return None;
	}
	Some((stream.time_base.den, stream.time_base.num))
}

fn print_frame(info: &FrameInfo, multiple_streams: bool) {
	let mut line = format!("Frame {}: pts={}", info.index, info.pts);
	if let (Some(w), Some(h)) = (info.width, info.height) {
		line.push_str(&format!(", width={w}, height={h}"));
	} else {
		match info.samples {
			Some(n) => line.push_str(&format!(", samples={n}")),
			None => line.push_str(", samples=unknown"),
		}
		if let Some(c) = info.channels {
			line.push_str(&format!(", channels={c}"));
		}
		if let Some(r) = info.rate {
			line.push_str(&format!(", rate={r}"));
		}
	}
	if multiple_streams {
		line.push_str(&format!(", stream={}", info.stream));
	}
	emit(&line);
}

fn print_json(input: &str, demuxer: &Input, streams: &[Stream], frames: &[FrameInfo]) {
	let metadata = demuxer.metadata();
	let streams: Vec<Value> = streams
		.iter()
		.map(|s| {
			json!({
				"index": s.id.0,
				"kind": format!("{:?}", s.kind).to_lowercase(),
				"codec": s.parameters.codec.id,
				"sample_rate": s.parameters.sample_rate,
				"channels": s.parameters.channels,
				"width": s.parameters.width,
				"height": s.parameters.height,
				"pixel_format": s.parameters.pixel_format,
				"frame_rate": frame_rate(s).map(|(num, den)| format!("{num}/{den}")),
			})
		})
		.collect();
	let frames: Vec<Value> = frames
		.iter()
		.map(|f| {
			json!({
				"index": f.index,
				"stream": f.stream,
				"pts": f.pts,
				"samples": f.samples,
				"channels": f.channels,
				"rate": f.rate,
				"width": f.width,
				"height": f.height,
			})
		})
		.collect();
	let document = json!({
		"input": input,
		"duration_seconds": demuxer.duration().as_seconds(),
		"metadata": {
			"title": metadata.title,
			"artist": metadata.artist,
			"album": metadata.album,
			"genre": metadata.genre,
			"date": metadata.date,
			"comment": metadata.comment,
		},
		"streams": streams,
		"frames": frames,
	});
	emit(&serde_json::to_string_pretty(&document).unwrap_or_default());
}
