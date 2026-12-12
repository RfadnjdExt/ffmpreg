#[derive(Debug)]
pub enum Message {
	Io(std::io::Error),
	Other(&'static str),
	Container(&'static str),
	Codec(&'static str),
}

pub type Result<T> = std::result::Result<T, Message>;

impl From<std::io::Error> for Message {
	fn from(err: std::io::Error) -> Self {
		Message::Io(err)
	}
}
impl From<&'static str> for Message {
	fn from(err: &'static str) -> Self {
		Message::Other(err)
	}
}

impl std::fmt::Display for Message {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Message::Io(err) => write!(f, "io error: {}", err),
			Message::Other(msg) => write!(f, "{}", msg),
			Message::Container(msg) => write!(f, "container error: {}", msg),
			Message::Codec(msg) => write!(f, "codec error: {}", msg),
		}
	}
}

impl std::error::Error for Message {}
