use crate::Message;
use crate::core::{CodecId, RawValue, Stream, StreamId, StreamKind, TimeBase};
use crate::message::Result;

pub const MAGIC: &str = "YUV4MPEG2";

/// Longest accepted stream or frame header line, newline excluded.
pub(super) const MAX_LINE: usize = 4096;
/// Largest accepted frame. 8K 4:4:4 at 16 bits needs about 200 MiB.
const MAX_FRAME_SIZE: u64 = 512 * 1024 * 1024;
/// Frame rate assumed when the header says it is unknown (`F0:0`).
const ASSUMED_FRAME_RATE: (u32, u32) = (25, 1);

/// Colorspace assumed when the header has no `C` tag.
const DEFAULT_COLORSPACE: &str = "420jpeg";

/// The `C` tag values this library understands, with the matching pixel format
/// name. Tags sharing a pixel format differ only in chroma siting; the first
/// one is used when writing a stream that did not come from a Y4M file.
const COLORSPACES: &[(&str, &str)] = &[
	("420jpeg", "yuv420p"),
	("420mpeg2", "yuv420p"),
	("420paldv", "yuv420p"),
	("420", "yuv420p"),
	("411", "yuv411p"),
	("422", "yuv422p"),
	("444", "yuv444p"),
	("444alpha", "yuva444p"),
	("mono", "gray"),
	("420p9", "yuv420p9le"),
	("420p10", "yuv420p10le"),
	("420p12", "yuv420p12le"),
	("420p14", "yuv420p14le"),
	("420p16", "yuv420p16le"),
	("422p9", "yuv422p9le"),
	("422p10", "yuv422p10le"),
	("422p12", "yuv422p12le"),
	("422p14", "yuv422p14le"),
	("422p16", "yuv422p16le"),
	("444p9", "yuv444p9le"),
	("444p10", "yuv444p10le"),
	("444p12", "yuv444p12le"),
	("444p14", "yuv444p14le"),
	("444p16", "yuv444p16le"),
	("mono9", "gray9le"),
	("mono10", "gray10le"),
	("mono12", "gray12le"),
	("mono16", "gray16le"),
];

// keys under which header fields travel in `Stream::metadata.raw`, so that a
// copy writes back what was read
const KEY_FRAME_RATE: &str = "y4m:framerate";
const KEY_INTERLACE: &str = "y4m:interlace";
const KEY_ASPECT: &str = "y4m:aspect";
const KEY_COLORSPACE: &str = "y4m:colorspace";
const KEY_EXTRA: &str = "y4m:extra";

/// The stream header of a YUV4MPEG2 file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Y4mFormat {
	pub width: u32,
	pub height: u32,
	/// Frames per second as `num:den`; `(0, 0)` means unknown.
	pub frame_rate: (u32, u32),
	/// `p`, `t`, `b` or `?`.
	pub interlace: Option<char>,
	/// Sample aspect ratio as written, for example `1:1`.
	pub aspect: Option<String>,
	/// The `C` tag without the letter; `None` means 4:2:0.
	pub colorspace: Option<String>,
	/// Every other parameter (`X...` extensions), in order.
	pub extra: Vec<String>,
}

impl Y4mFormat {
	/// Parses a header line without its newline.
	pub fn parse(line: &str) -> Result<Self> {
		let mut fields = line.split(' ').filter(|f| !f.is_empty());
		if fields.next() != Some(MAGIC) {
			return Err(Message::Container("invalid y4m header"));
		}

		let (mut width, mut height) = (None, None);
		let mut format = Self {
			width: 0,
			height: 0,
			frame_rate: (0, 0),
			interlace: None,
			aspect: None,
			colorspace: None,
			extra: Vec::new(),
		};

		for field in fields {
			let mut chars = field.chars();
			let tag = chars.next();
			let value = chars.as_str();
			match tag {
				Some('W') => width = Some(parse_dimension(value)?),
				Some('H') => height = Some(parse_dimension(value)?),
				Some('F') => format.frame_rate = parse_frame_rate(value)?,
				Some('I') => {
					format.interlace = match value {
						"p" => Some('p'),
						"t" => Some('t'),
						"b" => Some('b'),
						"?" => Some('?'),
						"m" => return Err(Message::Container("mixed-interlace y4m is not supported")),
						_ => return Err(Message::Container("invalid y4m interlacing")),
					}
				}
				Some('A') => format.aspect = Some(value.to_string()),
				Some('C') => format.colorspace = Some(value.to_string()),
				_ => format.extra.push(field.to_string()),
			}
		}

		format.width = width.ok_or(Message::Container("y4m header has no width"))?;
		format.height = height.ok_or(Message::Container("y4m header has no height"))?;
		format.frame_size()?;
		Ok(format)
	}

	/// The header line, without its newline.
	pub fn to_line(&self) -> String {
		let (num, den) = self.frame_rate;
		let mut line = format!("{MAGIC} W{} H{} F{num}:{den}", self.width, self.height);
		if let Some(interlace) = self.interlace {
			line.push_str(&format!(" I{interlace}"));
		}
		if let Some(aspect) = &self.aspect {
			line.push_str(&format!(" A{aspect}"));
		}
		if let Some(colorspace) = &self.colorspace {
			line.push_str(&format!(" C{colorspace}"));
		}
		for field in &self.extra {
			line.push(' ');
			line.push_str(field);
		}
		line
	}

	pub fn pixel_format(&self) -> Result<&'static str> {
		let tag = self.colorspace.as_deref().unwrap_or(DEFAULT_COLORSPACE);
		pixel_format_of(tag).ok_or(Message::Container("unsupported y4m colorspace"))
	}

	/// Bytes of picture data in every frame.
	pub fn frame_size(&self) -> Result<usize> {
		let pixel_format = self.pixel_format()?;
		let tag = self.colorspace.as_deref().unwrap_or(DEFAULT_COLORSPACE);
		let (width, height) = (u64::from(self.width), u64::from(self.height));

		// (number of extra planes, their width, their height)
		let (planes, plane_width, plane_height) = match tag {
			t if t.starts_with("mono") => (0_u64, 0, 0),
			t if t.starts_with("420") => (2, width.div_ceil(2), height.div_ceil(2)),
			t if t.starts_with("422") => (2, width.div_ceil(2), height),
			"411" => (2, width.div_ceil(4), height),
			"444alpha" => (3, width, height),
			_ => (2, width, height),
		};
		// high bit depth formats store each sample in two bytes
		let sample_bytes = if pixel_format.ends_with("le") { 2 } else { 1 };

		width
			.checked_mul(height)
			.and_then(|luma| {
				planes
					.checked_mul(plane_width.checked_mul(plane_height)?)
					.and_then(|chroma| luma.checked_add(chroma))
			})
			.and_then(|samples| samples.checked_mul(sample_bytes))
			.filter(|size| *size <= MAX_FRAME_SIZE)
			.and_then(|size| usize::try_from(size).ok())
			.ok_or(Message::Container("y4m frame is too large"))
	}

	/// Duration of one frame. An unknown frame rate counts as 25 fps.
	pub fn time_base(&self) -> TimeBase {
		let (num, den) = match self.frame_rate {
			(0, _) => ASSUMED_FRAME_RATE,
			rate => rate,
		};
		TimeBase::new(den, num)
	}

	/// Describes these frames as a raw video stream.
	pub(super) fn to_stream(&self) -> Result<Stream> {
		let mut stream = Stream::video(
			StreamId(0),
			self.width,
			self.height,
			self.pixel_format()?,
			CodecId::new("rawvideo"),
		);
		stream.time_base = self.time_base();

		let mut put = |key: &str, value: String| {
			stream.metadata.raw.insert(key.to_string(), RawValue::String(value));
		};
		if self.frame_rate == (0, 0) {
			put(KEY_FRAME_RATE, "0:0".to_string());
		}
		if let Some(interlace) = self.interlace {
			put(KEY_INTERLACE, interlace.to_string());
		}
		if let Some(aspect) = &self.aspect {
			put(KEY_ASPECT, aspect.clone());
		}
		if let Some(colorspace) = &self.colorspace {
			put(KEY_COLORSPACE, colorspace.clone());
		}
		if !self.extra.is_empty() {
			put(KEY_EXTRA, self.extra.join(" "));
		}
		Ok(stream)
	}

	/// The header needed to store `stream`. Size, frame rate and pixel format
	/// come from the stream itself; fields only Y4M has come from its metadata.
	pub(super) fn from_stream(stream: &Stream) -> Result<Self> {
		if stream.kind != StreamKind::Video {
			return Err(Message::Container("y4m only supports video streams"));
		}
		if stream.parameters.codec.id != "rawvideo" {
			return Err(Message::Container("y4m only supports the rawvideo codec"));
		}
		let get = |key: &str| match stream.metadata.raw.get(key) {
			Some(RawValue::String(value)) => Some(value.as_str()),
			_ => None,
		};

		let parameters = &stream.parameters;
		let width = parameters.width.filter(|w| *w > 0);
		let height = parameters.height.filter(|h| *h > 0);
		let pixel_format =
			parameters.pixel_format.as_deref().ok_or(Message::Container("missing pixel format"))?;

		// keep the original tag only while it still describes the stream
		let colorspace = match get(KEY_COLORSPACE) {
			Some(tag) if pixel_format_of(tag) == Some(pixel_format) => Some(tag.to_string()),
			None if pixel_format_of(DEFAULT_COLORSPACE) == Some(pixel_format) => None,
			_ => Some(
				COLORSPACES
					.iter()
					.find(|(_, name)| *name == pixel_format)
					.map(|(tag, _)| (*tag).to_string())
					.ok_or(Message::Container("pixel format cannot be stored in y4m"))?,
			),
		};

		let base = stream.time_base;
		if base.num == 0 || base.den == 0 {
			return Err(Message::Container("invalid video time base"));
		}
		let unknown = get(KEY_FRAME_RATE) == Some("0:0") && (base.den, base.num) == ASSUMED_FRAME_RATE;

		let format = Self {
			width: width.ok_or(Message::Container("missing video width"))?,
			height: height.ok_or(Message::Container("missing video height"))?,
			frame_rate: if unknown { (0, 0) } else { (base.den, base.num) },
			interlace: get(KEY_INTERLACE).and_then(|v| v.chars().next()),
			aspect: get(KEY_ASPECT).map(str::to_string),
			colorspace,
			extra: get(KEY_EXTRA).map(|v| v.split(' ').map(str::to_string).collect()).unwrap_or_default(),
		};
		format.frame_size()?;
		Ok(format)
	}
}

fn pixel_format_of(tag: &str) -> Option<&'static str> {
	COLORSPACES.iter().find(|(t, _)| *t == tag).map(|(_, name)| *name)
}

fn parse_dimension(value: &str) -> Result<u32> {
	value.parse().ok().filter(|v| *v > 0).ok_or(Message::Container("invalid y4m frame dimensions"))
}

fn parse_frame_rate(value: &str) -> Result<(u32, u32)> {
	let invalid = || Message::Container("invalid y4m frame rate");
	let (num, den) = value.split_once(':').ok_or_else(invalid)?;
	let num: u32 = num.parse().map_err(|_| invalid())?;
	let den: u32 = den.parse().map_err(|_| invalid())?;
	// either both are zero (unknown) or neither is
	if (num == 0) != (den == 0) {
		return Err(invalid());
	}
	Ok((num, den))
}
