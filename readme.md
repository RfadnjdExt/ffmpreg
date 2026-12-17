FFmpReg is a rust-native multimedia toolkit that decodes, transforms, and
encodes audio and video without requiring FFmpeg. It provides both a
command-line interface and a library API, allowing you to process media files
directly from the terminal or integrate media processing into Rust applications.
The project aims to deliver a safe, deterministic, and modular media processing
engine with a focus on explicit pipelines and developer control.

[Sponsoring](#sponsoring) | [License](/LICENSE) | [Discord](https://discord.gg/eF7WgdSc2v)

## Installation

To install the command-line tool, run:

```bash
cargo install ffmpreg
```

This downloads and compiles `ffmpreg`, placing the binary in your Cargo bin
directory.

To use `ffmpreg` as a library in your Rust project, add it to your `Cargo.toml`
dependencies:

```toml
[dependencies]
ffmpreg = "0.1"
```

## Getting Started

The simplest operation is transcoding a file from one format to another. For
example, reading a WAV file and writing it back:

```bash
ffmpreg -i input.wav -o output.wav
```

You can apply transforms to modify the media during processing. Transforms
execute in the order they appear and can perform operations such as gain
adjustment or normalization:

```bash
ffmpreg -i input.wav -o output.wav --apply gain=2.0 --apply normalize
```

Use `--codec` to convert the sample format. Widening (for example 16-bit to
24-bit or float) is lossless, narrowing rounds to the nearest value and clips
instead of wrapping:

```bash
ffmpreg -i input.wav -o output.wav --codec pcm_f32le
ffmpreg -i input.wav -o output.wav --codec pcm_s24le --apply normalize=0.9
```

Use `--rate` to change the sample rate and `--channels` to mix down to mono or
copy mono to several channels:

```bash
ffmpreg -i input.wav -o output.wav --rate 16000 --channels 1
ffmpreg -i input.wav -o phone.wav --rate 8000 --channels 1 --codec pcm_mulaw
```

The resampler is a polyphase windowed-sinc filter (100 dB stopband, flat up to
95% of the lower Nyquist frequency). Output stays time-aligned with the input.

When nothing needs to change (no `--apply`, and codec, rate and channel count
stay the same), packets are copied as they are (no decoding), so the audio data
is never touched.

To inspect a media file without transcoding, use the `--show` flag. This prints
the streams followed by frame-level metadata, similar to `ffprobe`, including
timing, sample count, channel configuration, and sample rate:

```bash
ffmpreg -i input.wav --show
```

Output example:

```
Input: input.wav
Duration: 00:00:03
Stream 0: audio, pcm_s16le, 44100 Hz, 2 ch

Frame 0: pts=0, samples=1024, channels=2, rate=44100
Frame 1: pts=1024, samples=1024, channels=2, rate=44100
```

Add `--json` to get the same information as a JSON document.

Batch processing is supported using glob patterns. Each file is processed
independently, in parallel (use `-j` to limit the number of workers):

```bash
ffmpreg -i "folder/*.wav" -o out/
```

Quote the pattern so `ffmpreg` expands it itself. Several inputs, an existing
directory, or an output path ending in `/` make `-o` a directory.

Output files are written to a temporary file first and renamed when the run
succeeds, so a failure never leaves a truncated file, and `ffmpreg` refuses to
overwrite its own input.

## Library

The library exposes the same primitives used internally by the CLI. A pipeline
reads packets from a container, decodes them into frames, optionally applies
transforms, encodes the frames, and writes them to an output container.

Example WAV transcoding pipeline:

```rust
use ffmpreg::container::{WavReader, WavWriter};
use ffmpreg::codecs::{PcmDecoder, PcmEncoder};
use ffmpreg::core::{Decoder, Encoder, Demuxer, Muxer, Timebase};
use std::fs::File;

fn main() -> std::io::Result<()> {
    let input = File::open("input.wav")?;
    let mut reader = WavReader::new(input)?;
    let format = reader.format();

    let output = File::create("output.wav")?;
    let mut writer = WavWriter::new(output, format)?;

    let mut decoder = PcmDecoder::new(format);
    let mut encoder = PcmEncoder::new(Timebase::new(1, format.sample_rate));

    while let Some(packet) = reader.read_packet()? {
        if let Some(frame) = decoder.decode(packet)? {
            if let Some(out_packet) = encoder.encode(frame)? {
                writer.write_packet(out_packet)?;
            }
        }
    }

    writer.finalize()?;
    Ok(())
}
```

## Core Concepts

Media processing revolves around two main data types: `Packet` and `Frame`. A
`Packet` represents encoded data in a container, while a `Frame` represents
decoded data ready for processing or playback. Data flows predictably: readers
demux containers into packets, decoders convert packets into frames, transforms
modify frames, encoders convert frames back into packets, and writers mux
packets into output files.

Example `Frame` structure:

```rust
pub struct Frame {
    pub data: Vec<u8>,
    pub pts: i64,
    pub timebase: Timebase,
    pub sample_rate: u32,
    pub channels: u8,
    pub nb_samples: usize,
}
```

Example `Packet` structure:

```rust
pub struct Packet {
    pub data: Vec<u8>,
    pub pts: i64,
    pub dts: i64,
    pub timebase: Timebase,
    pub stream_index: usize,
}
```

## Transforms

Transforms modify frames in the pipeline. Built-in transforms include `Gain` for
multiplying sample amplitudes and `Normalize` for scaling samples to a target
peak.

Example of applying transforms:

```rust
use ffmpreg::transform::{Gain, Normalize};
use ffmpreg::core::Transform;

let mut gain = Gain::new(2.0);
let mut normalize = Normalize::new(0.95);

let frame = decoder.decode(packet)?.unwrap();
let frame = gain.apply(frame)?;
let frame = normalize.apply(frame)?;
```

Custom transforms can be implemented by the `Transform` trait:

```rust
pub struct Invert;

impl Transform for Invert {
    fn apply(&mut self, mut frame: Frame) -> Result<Frame> {
        for i in (0..frame.data.len()).step_by(2) {
            let sample = i16::from_le_bytes([frame.data[i], frame.data[i + 1]]);
            let inverted = (-sample).to_le_bytes();
            frame.data[i] = inverted[0];
            frame.data[i + 1] = inverted[1];
        }
        Ok(frame)
    }

    fn name(&self) -> &'static str {
        "invert"
    }
}
```

CLI transforms are specified as `name=value` pairs:

```bash
ffmpreg -i input.wav -o output.wav --apply gain=1.5 --apply normalize=0.9
```

## Formats

- **WAV**: uncompressed audio, suitable for lossless pipelines.
- **Y4M**: raw video frames with a text-based header.

Codecs:

- **PCM**: `pcm_u8`, `pcm_s16le`, `pcm_s24le`, `pcm_s32le`, `pcm_f32le`,
  `pcm_f64le`. Decoded frames use 16-bit, 32-bit, f32 or f64 samples
  (8-bit widens to 16-bit and 24-bit to 32-bit, both without loss).
- **G.711**: `pcm_alaw` and `pcm_mulaw`, decoded to 16-bit and encoded to the
  nearest code.
- **ADPCM**: `adpcm_ima_wav` and `adpcm_ms`, mono or stereo, 4 bits per sample
  in WAV. Decoded audio is trimmed to the length in the `fact` chunk. Seeking
  lands on block boundaries.
- **Raw video**: passes through YUV frame data unchanged.

Video follows the same pipeline as audio. Y4M files can be inspected and
copied:

```bash
ffmpreg -i input.y4m --show
ffmpreg -i input.y4m -o output.y4m
```

4:2:0, 4:2:2, 4:4:4 (with or without alpha), 4:1:1 and grayscale are supported,
including 9 to 16 bit variants. Mixed-interlace (`Im`) files are rejected, and
the audio options (`--apply`, `--codec`, `--rate`, `--channels`) do not apply
to video.

From Rust, the stream description carries the picture format:

```rust
use ffmpreg::core::Demuxer;
use ffmpreg::io::Input;

let demuxer = Input::open("input.y4m")?;
for stream in demuxer.streams().iter() {
    let p = &stream.parameters;
    println!("{:?}x{:?} {:?}", p.width, p.height, p.pixel_format);
    println!("Frame rate: {}/{}", stream.time_base.den, stream.time_base.num);
}
```

## CLI Reference

- `-i`: input file, URL or glob pattern (several values allowed). URLs are
  streamed, not downloaded first: memory use stays flat on large files, seeking
  uses HTTP `Range` requests, and a dropped connection is resumed from where it
  stopped. Servers without `Range` support still work (reads restart from the
  beginning when a seek goes backwards). If the remote file changes while it is
  being read, the run stops with an error.
- `-o`: output file or directory.
- `--show`: inspection mode, prints stream and frame metadata.
- `--json`: with `--show`, print JSON.
- `--apply`: add transform to pipeline (multiple allowed, applied in order).
- `--codec`: output codec: `copy` (default), `pcm_u8`, `pcm_s16le`, `pcm_s24le`,
  `pcm_s32le`, `pcm_f32le`, `pcm_f64le`, `pcm_alaw`, `pcm_mulaw`,
  `adpcm_ima_wav` or `adpcm_ms`.
- `--rate`: output sample rate in Hz. Ratios between common rates work; ratios
  that would need an oversized filter (such as 44100 to 44123) are rejected.
- `--channels`: output channel count; only conversion to or from mono.
- `-j`, `--jobs`: files processed in parallel (default: number of CPUs).

Transforms available to `--apply`:

- `gain=<factor>`: multiply amplitude; integer results are clamped, never
  wrapped, and float samples keep their headroom.
- `normalize[=<peak>]`: scale to a target peak in (0, 1], default 0.95. The
  CLI measures the peak of the whole stream first, then applies one factor, so
  dynamics are preserved.

Transforms work on every PCM and ADPCM format above and keep the stream's codec. Channel
and rate conversion run before them, so gain and normalize act on the signal
that is written.

## Testing

`cargo test` also runs a deterministic fuzz test that feeds damaged copies of
every supported container and codec through the whole pipeline and fails on any
panic or oversized allocation. For a longer run:

```sh
FFMPREG_FUZZ_ITERATIONS=200000 cargo test --release --test fuzz
```

## Sponsoring

FFmpReg is an open-source project released under the [Apache 2.0](/LICENSE) License,
free for any use, including commercial.
A permissive license helps the project grow and be useful for everyone.

This project takes a huge amount of work,
studying codec algorithms and implementing them from scratch.

Your support helps cover internet, energy, and tools,
and keeps me coding full-time for the community ^-^

If you decide on a one-time contribution of $500 or more, and there’s something I can help you with, please let me know!

[Support me on Ko-fi](https://ko-fi.com/yazaldefilimone)

## Versioning

FFmpReg uses `MAJOR.MINOR.PATCH`.

- **MAJOR**: incompatible API changes or major new features
- **MINOR**: new features compatible with existing APIs
- **PATCH**: bug fixes or small adjustments

Pre-1.0 releases are functional but APIs may change.
1.0 marks API stability and includes minimum beta features.
Release tags reflect tested versions; dev branches evolve faster.

## Goals

FFmpReg aims to be a safe, reliable, and maintainable Rust-native alternative
to FFmpeg. The project emphasizes deterministic and explicit pipelines, clear
developer control, and minimal runtime surprises. All development prioritizes
safety by avoiding `unsafe` code wherever possible, minimizing `unwrap`
usage, reducing panics, and keeping external dependencies to a minimum. The
goal is to provide a high-performance media processing engine that is easy to
understand, integrate, and extend while maintaining strong Rust safety
guarantees.

[![Star History Chart](https://api.star-history.com/chart?repos=yazaldefilimone/ffmpreg&type=date&legend=top-left)](https://www.star-history.com/?repos=yazaldefilimone%2Fffmpreg&type=date&legend=top-left)

