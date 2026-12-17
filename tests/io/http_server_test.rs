//! `HttpIo` against a small server on the loopback interface, so these run
//! without network access.

use ffmpreg::io::{HttpIo, Io};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq)]
enum Server {
	Ranges,
	/// Answers every request with the whole file.
	NoRanges,
	/// Like `Ranges`, but the first response breaks off after this many bytes.
	DropsFirstAfter(usize),
}

/// Serves `content` and records the `Range` header of every request.
fn serve(content: Vec<u8>, mode: Server) -> (String, Arc<Mutex<Vec<Option<String>>>>) {
	let listener = TcpListener::bind("127.0.0.1:0").unwrap();
	let url = format!("http://{}/file.wav", listener.local_addr().unwrap());
	let requests = Arc::new(Mutex::new(Vec::new()));
	let log = requests.clone();
	std::thread::spawn(move || {
		for stream in listener.incoming().flatten() {
			let range = read_range(&stream);
			let first = {
				let mut log = log.lock().unwrap();
				log.push(range.clone());
				log.len() == 1
			};
			respond(stream, &content, mode, range, first);
		}
	});
	(url, requests)
}

fn read_range(stream: &TcpStream) -> Option<String> {
	let mut range = None;
	for line in BufReader::new(stream).lines() {
		let line = line.unwrap().to_ascii_lowercase();
		if line.is_empty() {
			break;
		}
		if let Some(value) = line.strip_prefix("range: ") {
			range = Some(value.to_string());
		}
	}
	range
}

fn respond(
	mut stream: TcpStream,
	content: &[u8],
	mode: Server,
	range: Option<String>,
	first: bool,
) {
	let start = range
		.filter(|_| mode != Server::NoRanges)
		.and_then(|r| r.strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok());
	let (status, extra, body) = match start {
		Some(start) => (
			"206 Partial Content",
			format!("Content-Range: bytes {start}-{}/{}\r\n", content.len() - 1, content.len()),
			&content[start..],
		),
		None => ("200 OK", String::new(), content),
	};
	let header = format!(
		"HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
		body.len()
	);
	let sent = match mode {
		Server::DropsFirstAfter(limit) if first => &body[..limit],
		_ => body,
	};
	// the client may hang up early when it seeks elsewhere
	let _ = stream.write_all(header.as_bytes()).and_then(|()| stream.write_all(sent));
}

/// A megabyte in which every position is recognisable.
fn content() -> Vec<u8> {
	(0..1_000_000u32).map(|i| (i % 251) as u8).collect()
}

fn read_at(http: &mut HttpIo, position: usize, len: usize) -> Vec<u8> {
	http.seek(position as u64).unwrap();
	let mut out = vec![0; len];
	let mut filled = 0;
	while filled < len {
		let n = http.read(&mut out[filled..]).unwrap();
		if n == 0 {
			break;
		}
		filled += n;
	}
	out.truncate(filled);
	out
}

#[test]
fn reading_in_order_uses_a_single_request() {
	let data = content();
	let (url, requests) = serve(data.clone(), Server::Ranges);
	let mut http = HttpIo::open(&url).unwrap();

	assert_eq!(http.size().unwrap(), data.len() as u64);
	// probe the start and go back, as format detection does
	assert_eq!(read_at(&mut http, 0, 4096), data[..4096]);
	assert_eq!(read_at(&mut http, 0, data.len() + 10), data);
	assert_eq!(*requests.lock().unwrap(), [None]);
}

#[test]
fn only_distant_seeks_send_range_requests() {
	let data = content();
	let (url, requests) = serve(data.clone(), Server::Ranges);
	let mut http = HttpIo::open(&url).unwrap();

	for position in [100_000, 120_000, 900_000, 10, 500_000] {
		assert_eq!(read_at(&mut http, position, 100), data[position..position + 100], "{position}");
	}
	// the first is near enough to read through, and offset 10 is still kept
	let expected = [None, Some("bytes=900000-".into()), Some("bytes=500000-".into())];
	assert_eq!(*requests.lock().unwrap(), expected);

	assert!(read_at(&mut http, data.len(), 10).is_empty());
	assert!(read_at(&mut http, data.len() + 1000, 10).is_empty());
}

#[test]
fn seeking_works_without_range_support() {
	let data = content();
	let (url, _) = serve(data.clone(), Server::NoRanges);
	let mut http = HttpIo::open(&url).unwrap();

	for position in [800_000, 100_000, 999_990, 0] {
		let end = (position + 100).min(data.len());
		assert_eq!(read_at(&mut http, position, 100), data[position..end], "{position}");
	}
}

#[test]
fn a_broken_connection_is_resumed() {
	let data = content();
	let (url, requests) = serve(data.clone(), Server::DropsFirstAfter(300_000));
	let mut http = HttpIo::open(&url).unwrap();

	assert_eq!(read_at(&mut http, 0, data.len()), data);
	let requests = requests.lock().unwrap();
	assert_eq!(requests.len(), 2, "{requests:?}");
	assert!(requests[1].is_some(), "{requests:?}");
}

#[test]
fn a_missing_file_is_an_error() {
	let listener = TcpListener::bind("127.0.0.1:0").unwrap();
	let url = format!("http://{}/nothing", listener.local_addr().unwrap());
	std::thread::spawn(move || {
		let (mut stream, _) = listener.accept().unwrap();
		read_range(&stream);
		let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
	});

	let error = HttpIo::open(&url).err().expect("404 must fail");
	assert!(error.to_string().contains("404"), "{error}");
}
