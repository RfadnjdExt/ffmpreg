/// A sliding window over one channel's input history, addressed by absolute
/// sample index (index 0 is the first real input sample).
#[derive(Debug, Clone)]
pub struct DelayLine {
	buffer: Vec<f64>,
	/// Absolute index of `buffer[0]`.
	origin: i64,
}

impl DelayLine {
	/// Starts with `silence` zero samples before index 0, standing in for the
	/// signal before the stream began.
	pub fn new(silence: usize) -> Self {
		Self { buffer: vec![0.0; silence], origin: -(silence as i64) }
	}

	pub fn push(&mut self, sample: f64) {
		self.buffer.push(sample);
	}

	pub fn push_silence(&mut self, count: usize) {
		self.buffer.resize(self.buffer.len() + count, 0.0);
	}

	/// `len` consecutive samples starting at absolute index `start`.
	/// The caller guarantees they are inside the buffered range.
	pub fn window(&self, start: i64, len: usize) -> &[f64] {
		let from = (start - self.origin) as usize;
		&self.buffer[from..from + len]
	}

	/// Forgets everything before absolute index `index`.
	pub fn discard_before(&mut self, index: i64) {
		if index <= self.origin {
			return;
		}
		let count = ((index - self.origin) as usize).min(self.buffer.len());
		self.buffer.drain(..count);
		self.origin += count as i64;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn windows_use_absolute_indices() {
		let mut line = DelayLine::new(2);
		for i in 0..5 {
			line.push(f64::from(i));
		}
		assert_eq!(line.window(-2, 4), &[0.0, 0.0, 0.0, 1.0]);
		line.discard_before(2);
		assert_eq!(line.window(2, 3), &[2.0, 3.0, 4.0]);
		line.push_silence(1);
		assert_eq!(line.window(4, 2), &[4.0, 0.0]);
	}
}
