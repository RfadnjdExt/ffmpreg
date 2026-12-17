use crate::Message;
use crate::io::Io;
use crate::message::Result;
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::{CONTENT_RANGE, ETAG, RANGE};
use std::io::{Error, Read};

/// The first bytes of a resource are kept, so that going back to the headers
/// after probing them does not need another request.
const HEAD_LIMIT: usize = 64 * 1024;
/// A forward seek shorter than this reads through the open response instead of
/// starting a new request.
const SKIP_LIMIT: u64 = 256 * 1024;
/// How often in a row a broken connection is resumed before giving up.
const MAX_RETRIES: u32 = 3;

/// Reads a remote file over HTTP.
///
/// The body is streamed, so memory use does not grow with the file. Seeking
/// sends a `Range` request; servers that ignore it still work, at the price of
/// downloading the skipped part again.
pub struct HttpIo {
	client: Client,
	url: String,
	/// The first `head.len()` bytes of the resource.
	head: Vec<u8>,
	body: Response,
	/// Offset of the next byte `body` delivers.
	body_position: u64,
	/// Offset of the next byte `read` returns.
	cursor: u64,
	content_length: Option<u64>,
	/// Identifies the version being read, to notice if it is replaced.
	etag: Option<Vec<u8>>,
}

impl HttpIo {
	pub fn open(url: &str) -> Result<Self> {
		let client = Client::builder().build().map_err(http_error)?;
		let body = client.get(url).send().map_err(http_error)?;
		if !body.status().is_success() {
			return Err(status_error(body.status()));
		}

		Ok(Self {
			content_length: body.content_length(),
			etag: body.headers().get(ETAG).map(|v| v.as_bytes().to_vec()),
			client,
			url: url.to_string(),
			head: Vec::new(),
			body,
			body_position: 0,
			cursor: 0,
		})
	}

	/// Replaces the current response with one that starts at `offset`, or at 0
	/// when the server does not serve ranges.
	fn request_from(&mut self, offset: u64) -> Result<()> {
		let response = self
			.client
			.get(&self.url)
			.header(RANGE, format!("bytes={offset}-"))
			.send()
			.map_err(http_error)?;

		let etag = response.headers().get(ETAG).map(|v| v.as_bytes());
		if self.etag.is_some() && etag.is_some() && etag != self.etag.as_deref() {
			return Err(Message::Other("remote file changed while reading"));
		}

		let start = match response.status() {
			StatusCode::PARTIAL_CONTENT => {
				let expected = format!("bytes {offset}-");
				let range = response.headers().get(CONTENT_RANGE);
				if !range.is_some_and(|v| v.as_bytes().starts_with(expected.as_bytes())) {
					return Err(Message::Other("server answered with a different range"));
				}
				offset
			}
			StatusCode::OK => {
				if self.content_length.is_some() && response.content_length() != self.content_length {
					return Err(Message::Other("remote file changed while reading"));
				}
				0
			}
			status => return Err(status_error(status)),
		};

		self.body = response;
		self.body_position = start;
		Ok(())
	}

	/// Reads the next bytes of the current response, resuming it if the
	/// connection breaks. Returns 0 only at the end of the resource.
	fn pull(&mut self, buf: &mut [u8]) -> Result<usize> {
		let mut retries = 0;
		let n = loop {
			let failure = match self.body.read(buf) {
				Ok(0) if self.content_length.is_some_and(|len| self.body_position < len) => {
					Message::Other("http connection closed early")
				}
				Ok(n) => break n,
				Err(error) => Message::Io(error),
			};
			if retries == MAX_RETRIES {
				return Err(failure);
			}
			retries += 1;

			let resume_at = self.body_position;
			self.request_from(resume_at)?;
			// a server without range support starts over
			self.discard_until(resume_at)?;
		};

		let head_grows = self.body_position == self.head.len() as u64;
		if head_grows && self.head.len() < HEAD_LIMIT {
			let keep = n.min(HEAD_LIMIT - self.head.len());
			self.head.extend_from_slice(&buf[..keep]);
		}
		self.body_position += n as u64;
		Ok(n)
	}

	fn discard_until(&mut self, offset: u64) -> Result<()> {
		let mut sink = [0u8; 8192];
		while self.body_position < offset {
			let want = (offset - self.body_position).min(sink.len() as u64) as usize;
			if self.pull(&mut sink[..want])? == 0 {
				break;
			}
		}
		Ok(())
	}
}

impl Io for HttpIo {
	fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
		if buf.is_empty() || self.content_length.is_some_and(|len| self.cursor >= len) {
			return Ok(0);
		}

		if let Some(kept) = usize::try_from(self.cursor).ok().and_then(|at| self.head.get(at..))
			&& !kept.is_empty()
		{
			let n = kept.len().min(buf.len());
			buf[..n].copy_from_slice(&kept[..n]);
			self.cursor += n as u64;
			return Ok(n);
		}

		let ahead = self.cursor.checked_sub(self.body_position);
		if ahead.is_none_or(|distance| distance > SKIP_LIMIT) {
			self.request_from(self.cursor)?;
		}
		self.discard_until(self.cursor)?;
		if self.body_position < self.cursor {
			return Ok(0); // the resource ends before the cursor
		}

		let n = self.pull(buf)?;
		self.cursor += n as u64;
		Ok(n)
	}

	/// Only moves the cursor; nothing is transferred until the next `read`.
	/// As with files, seeking past the end is allowed and reads nothing.
	fn seek(&mut self, position: u64) -> Result<()> {
		self.cursor = position;
		Ok(())
	}

	fn size(&self) -> Result<u64> {
		match self.content_length {
			Some(len) => Ok(len),
			None => Err("content-length unknown".into()),
		}
	}

	fn write(&mut self, _: &[u8]) -> Result<usize> {
		Err("write not supported on http".into())
	}
}

fn http_error(error: reqwest::Error) -> Message {
	Message::Io(Error::other(error.to_string()))
}

fn status_error(status: StatusCode) -> Message {
	Message::Io(Error::other(format!("http request failed: {status}")))
}
