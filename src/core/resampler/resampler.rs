use super::delay_line::DelayLine;
use super::filter_bank::FilterBank;
use crate::Message;
use crate::message::Result;

/// Default stopband attenuation in dB (better than 16-bit quantization noise).
pub const DEFAULT_ATTENUATION_DB: f64 = 100.0;
/// Default transition band as a fraction of the lower Nyquist frequency:
/// flat up to 95% of Nyquist, fully attenuated from 100%.
pub const DEFAULT_TRANSITION: f64 = 0.05;

/// Streaming polyphase sample-rate converter for interleaved `f64` audio.
///
/// The ratio `out_rate / in_rate` is reduced to `up / down`; output sample `k`
/// is the input signal evaluated at time `k * down / up` (in input samples)
/// through a windowed-sinc low-pass. Output is time-aligned with the input:
/// no delay is added and the first output sample sits at time 0. Samples
/// before the start and after the end of the stream count as silence, so the
/// last `taps / 2` input samples are still fully represented by `flush`.
#[derive(Debug, Clone)]
pub struct Resampler {
	up: usize,
	down: usize,
	channels: usize,
	bank: FilterBank,
	lines: Vec<DelayLine>,
	/// Samples per channel in the delay lines so far, flush silence included.
	pushed: u64,
	/// Real input samples per channel received so far.
	input_len: u64,
	/// Index of the next output sample to produce.
	next_output: u64,
}

impl Resampler {
	pub fn new(in_rate: u32, out_rate: u32, channels: usize) -> Result<Self> {
		Self::with_quality(in_rate, out_rate, channels, DEFAULT_ATTENUATION_DB, DEFAULT_TRANSITION)
	}

	pub fn with_quality(
		in_rate: u32,
		out_rate: u32,
		channels: usize,
		attenuation_db: f64,
		transition: f64,
	) -> Result<Self> {
		if in_rate == 0 || out_rate == 0 {
			return Err(Message::Other("sample rate must be greater than zero"));
		}
		if channels == 0 {
			return Err(Message::Other("channel count must be greater than zero"));
		}
		if !(0.0..=1.0).contains(&transition) || transition == 0.0 || attenuation_db <= 8.0 {
			return Err(Message::Other("invalid resampler quality settings"));
		}

		let divisor = gcd(in_rate, out_rate);
		let up = (out_rate / divisor) as usize;
		let down = (in_rate / divisor) as usize;
		let bank = FilterBank::design(up, in_rate, out_rate, attenuation_db, transition)?;
		let lines = Self::fresh_lines(channels, bank.taps());

		Ok(Self { up, down, channels, bank, lines, pushed: 0, input_len: 0, next_output: 0 })
	}

	fn fresh_lines(channels: usize, taps: usize) -> Vec<DelayLine> {
		(0..channels).map(|_| DelayLine::new(taps / 2)).collect()
	}

	/// The reduced ratio as `(up, down)`.
	pub fn ratio(&self) -> (usize, usize) {
		(self.up, self.down)
	}

	pub fn channels(&self) -> usize {
		self.channels
	}

	/// Number of output samples (per channel) produced so far.
	pub fn output_position(&self) -> u64 {
		self.next_output
	}

	/// Number of output samples a stream of `input_len` samples ends up with.
	pub fn output_len(&self, input_len: u64) -> u64 {
		(input_len * self.up as u64).div_ceil(self.down as u64)
	}

	/// Back to the state of a new resampler, ready for another stream.
	pub fn reset(&mut self) {
		self.lines = Self::fresh_lines(self.channels, self.bank.taps());
		self.pushed = 0;
		self.input_len = 0;
		self.next_output = 0;
	}

	fn is_passthrough(&self) -> bool {
		self.up == 1 && self.down == 1
	}

	/// Feeds interleaved samples and returns all output that is ready. A
	/// trailing partial sample frame is ignored.
	pub fn process(&mut self, input: &[f64]) -> Vec<f64> {
		let frames = (input.len() / self.channels) as u64;

		if self.is_passthrough() {
			self.input_len += frames;
			self.next_output += frames;
			return input[..frames as usize * self.channels].to_vec();
		}

		for frame in input.chunks_exact(self.channels) {
			for (line, sample) in self.lines.iter_mut().zip(frame) {
				line.push(*sample);
			}
		}
		self.pushed += frames;
		self.input_len += frames;
		self.generate(None)
	}

	/// Finishes the stream: returns the output that still depends on the last
	/// input samples. The resampler must be `reset` before it is reused.
	pub fn flush(&mut self) -> Vec<f64> {
		if self.is_passthrough() {
			return Vec::new();
		}

		let lookahead = self.bank.taps() / 2;
		for line in &mut self.lines {
			line.push_silence(lookahead);
		}
		self.pushed += lookahead as u64;
		let end = self.output_len(self.input_len);
		self.generate(Some(end))
	}

	/// Convenience: resamples a whole interleaved signal at once.
	pub fn process_all(&mut self, input: &[f64]) -> Vec<f64> {
		let mut out = self.process(input);
		out.extend(self.flush());
		out
	}

	fn generate(&mut self, limit: Option<u64>) -> Vec<f64> {
		let taps = self.bank.taps();
		let half = (taps / 2) as i64;
		let (up, down) = (self.up as u64, self.down as u64);
		let mut out = Vec::new();

		while limit.is_none_or(|end| self.next_output < end) {
			let position = self.next_output * down;
			let base = (position / up) as i64;
			let phase = (position % up) as usize;
			// the filter reads inputs base - taps/2 + 1 ..= base + taps/2
			if base + half >= self.pushed as i64 {
				break;
			}

			let coefficients = self.bank.phase(phase);
			let start = base - half + 1;
			for line in &self.lines {
				let window = line.window(start, taps);
				out.push(dot(coefficients, window));
			}
			self.next_output += 1;
		}

		let keep_from = ((self.next_output * down) / up) as i64 - half + 1;
		for line in &mut self.lines {
			line.discard_before(keep_from);
		}
		out
	}
}

/// Independent accumulators in `dot`. Float addition is not associative, so the
/// compiler only vectorizes the sum when it is written as separate lanes.
const LANES: usize = 8;

fn dot(a: &[f64], b: &[f64]) -> f64 {
	let (a_blocks, a_rest) = a.as_chunks::<LANES>();
	let (b_blocks, b_rest) = b.as_chunks::<LANES>();
	let mut sums = [0.0; LANES];
	for (x, y) in a_blocks.iter().zip(b_blocks) {
		for lane in 0..LANES {
			sums[lane] += x[lane] * y[lane];
		}
	}
	let rest: f64 = a_rest.iter().zip(b_rest).map(|(x, y)| x * y).sum();
	sums.iter().sum::<f64>() + rest
}

fn gcd(a: u32, b: u32) -> u32 {
	if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::f64::consts::PI;

	fn sine(freq: f64, rate: f64, len: usize, phase: f64) -> Vec<f64> {
		(0..len).map(|i| (2.0 * PI * freq * i as f64 / rate + phase).sin()).collect()
	}

	fn rms(values: &[f64]) -> f64 {
		(values.iter().map(|v| v * v).sum::<f64>() / values.len() as f64).sqrt()
	}

	/// Largest absolute difference after skipping `margin` samples at both ends.
	fn max_error(a: &[f64], b: &[f64], margin: usize) -> f64 {
		assert_eq!(a.len(), b.len());
		a[margin..a.len() - margin]
			.iter()
			.zip(&b[margin..b.len() - margin])
			.map(|(x, y)| (x - y).abs())
			.fold(0.0, f64::max)
	}

	#[test]
	fn dot_handles_every_remainder_length() {
		for len in 0..3 * LANES {
			let a: Vec<f64> = (0..len).map(|i| i as f64 + 1.0).collect();
			let b = vec![2.0; len];
			assert_eq!(dot(&a, &b), (len * (len + 1)) as f64, "length {len}");
		}
	}

	#[test]
	fn ratio_is_reduced() {
		assert_eq!(Resampler::new(44_100, 48_000, 1).unwrap().ratio(), (160, 147));
		assert_eq!(Resampler::new(48_000, 44_100, 1).unwrap().ratio(), (147, 160));
		assert_eq!(Resampler::new(8_000, 16_000, 1).unwrap().ratio(), (2, 1));
		assert_eq!(Resampler::new(48_000, 16_000, 1).unwrap().ratio(), (1, 3));
	}

	#[test]
	fn output_length_follows_the_ratio() {
		for (from, to) in [(44_100, 48_000), (48_000, 44_100), (44_100, 16_000), (8_000, 44_100)] {
			let mut resampler = Resampler::new(from, to, 1).unwrap();
			let out = resampler.process_all(&vec![0.0; from as usize]);
			assert_eq!(out.len(), to as usize, "{from} -> {to}");
		}
		// a length that is not a multiple of the ratio rounds up
		let mut resampler = Resampler::new(44_100, 48_000, 1).unwrap();
		assert_eq!(resampler.process_all(&vec![0.0; 1000]).len(), 1089);
	}

	#[test]
	fn constant_input_stays_constant() {
		let mut resampler = Resampler::new(44_100, 48_000, 1).unwrap();
		let out = resampler.process_all(&vec![0.5; 20_000]);
		let margin = 600;
		for (i, v) in out[margin..out.len() - margin].iter().enumerate() {
			assert!((v - 0.5).abs() < 1e-9, "sample {}: {v}", i + margin);
		}
	}

	#[test]
	fn sine_survives_upsampling_and_downsampling() {
		for (from, to, freq) in [
			(44_100, 48_000, 1_000.0),
			(48_000, 44_100, 1_000.0),
			(8_000, 44_100, 440.0),
			(48_000, 16_000, 5_000.0),
		] {
			let input = sine(freq, f64::from(from), from as usize, 0.3);
			let expected = sine(freq, f64::from(to), to as usize, 0.3);
			let mut resampler = Resampler::new(from, to, 1).unwrap();
			let out = resampler.process_all(&input);
			let error = max_error(&out, &expected, 1500);
			assert!(error < 1e-4, "{from} -> {to}: max error {error}");
		}
	}

	#[test]
	fn frequencies_above_the_new_nyquist_are_removed() {
		// 10 kHz cannot exist at 16 kHz (Nyquist 8 kHz): it must vanish instead of aliasing to 6 kHz
		let input = sine(10_000.0, 48_000.0, 48_000, 0.0);
		let mut resampler = Resampler::new(48_000, 16_000, 1).unwrap();
		let out = resampler.process_all(&input);
		let level = rms(&out[1500..out.len() - 1500]);
		assert!(level < 3e-5, "residual {level} ({:.1} dB)", 20.0 * level.log10());

		// and the same for 40 kHz -> 16 kHz (an image of 8 kHz after naive decimation)
		let input = sine(20_000.0, 96_000.0, 96_000, 0.0);
		let mut resampler = Resampler::new(96_000, 16_000, 1).unwrap();
		let out = resampler.process_all(&input);
		assert!(rms(&out[1500..out.len() - 1500]) < 3e-5);
	}

	#[test]
	fn passband_gain_is_flat() {
		// 7 kHz at 48 kHz -> 16 kHz is below 95% of the 8 kHz Nyquist
		let input = sine(7_000.0, 48_000.0, 48_000, 0.0);
		let mut resampler = Resampler::new(48_000, 16_000, 1).unwrap();
		let out = resampler.process_all(&input);
		let gain = rms(&out[1500..out.len() - 1500]) / (0.5f64).sqrt();
		assert!((gain - 1.0).abs() < 1e-4, "gain {gain}");
	}

	#[test]
	fn output_is_time_aligned() {
		// an impulse at input index 1000 must peak at output index 1000 * 48000/44100 = 1088.44
		let mut input = vec![0.0; 3000];
		input[1000] = 1.0;
		let mut resampler = Resampler::new(44_100, 48_000, 1).unwrap();
		let out = resampler.process_all(&input);
		let peak = out.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
		assert!((1088..=1089).contains(&peak), "peak at {peak}");

		// a 2x upsample puts it exactly on output index 2000
		let mut resampler = Resampler::new(8_000, 16_000, 1).unwrap();
		let out = resampler.process_all(&input);
		let peak = out.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
		assert_eq!(peak, 2000);
		// The low-pass cuts at 97.5% of Nyquist, so it is not an interpolating filter:
		// by the Poisson sum formula an impulse comes back with height 2 * cutoff = 0.975.
		assert!((out[2000] - 0.975).abs() < 1e-6, "{}", out[2000]);
	}

	#[test]
	fn chunked_processing_matches_one_shot_exactly() {
		let input = sine(1_234.0, 44_100.0, 30_000, 0.1);
		let whole = Resampler::new(44_100, 48_000, 1).unwrap().process_all(&input);

		for chunk in [1usize, 7, 100, 1024, 5000] {
			let mut resampler = Resampler::new(44_100, 48_000, 1).unwrap();
			let mut out = Vec::new();
			for part in input.chunks(chunk) {
				out.extend(resampler.process(part));
			}
			out.extend(resampler.flush());
			assert_eq!(out, whole, "chunk size {chunk}");
		}
	}

	#[test]
	fn channels_are_independent() {
		let left = sine(500.0, 44_100.0, 12_000, 0.0);
		let right = sine(3_000.0, 44_100.0, 12_000, 1.0);
		let interleaved: Vec<f64> = left.iter().zip(&right).flat_map(|(l, r)| [*l, *r]).collect();

		let both = Resampler::new(44_100, 32_000, 2).unwrap().process_all(&interleaved);
		let only_left = Resampler::new(44_100, 32_000, 1).unwrap().process_all(&left);
		let only_right = Resampler::new(44_100, 32_000, 1).unwrap().process_all(&right);

		assert_eq!(both.len(), only_left.len() * 2);
		for (i, (l, r)) in only_left.iter().zip(&only_right).enumerate() {
			assert_eq!(both[i * 2], *l);
			assert_eq!(both[i * 2 + 1], *r);
		}
	}

	#[test]
	fn equal_rates_pass_through_untouched() {
		let input = sine(1_000.0, 44_100.0, 5_000, 0.0);
		let mut resampler = Resampler::new(44_100, 44_100, 1).unwrap();
		assert_eq!(resampler.process_all(&input), input);
	}

	#[test]
	fn reset_makes_the_resampler_reusable() {
		let input = sine(1_000.0, 44_100.0, 10_000, 0.0);
		let mut resampler = Resampler::new(44_100, 48_000, 1).unwrap();
		let first = resampler.process_all(&input);
		resampler.reset();
		assert_eq!(resampler.output_position(), 0);
		assert_eq!(resampler.process_all(&input), first);
	}

	#[test]
	fn invalid_settings_are_errors_not_panics() {
		assert!(Resampler::new(0, 48_000, 1).is_err());
		assert!(Resampler::new(44_100, 0, 1).is_err());
		assert!(Resampler::new(44_100, 48_000, 0).is_err());
		assert!(Resampler::new(44_100, 44_123, 1).is_err());
		assert!(Resampler::with_quality(44_100, 48_000, 1, 100.0, 0.0).is_err());
	}
}
