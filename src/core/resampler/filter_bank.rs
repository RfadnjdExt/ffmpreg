use crate::Message;
use crate::message::Result;
use std::f64::consts::PI;

/// Upper bound on stored coefficients (about 32 MiB). Ratios whose reduced
/// form needs more are rejected instead of eating memory.
const MAX_COEFFICIENTS: usize = 4_000_000;

/// Polyphase low-pass filter bank: a Kaiser-windowed sinc split into `phases`
/// sub-filters of `taps` coefficients each.
///
/// The prototype filter is designed at `in_rate * phases` Hz and centered on a
/// multiple of `phases`, so the resampler can output samples at exactly the
/// right time without any group delay.
#[derive(Debug, Clone)]
pub struct FilterBank {
	phases: usize,
	taps: usize,
	/// Phase-major and stored in reverse tap order, so a forward dot product
	/// with a window of consecutive input samples applies the filter.
	coefficients: Vec<f64>,
}

impl FilterBank {
	/// Designs the filter for converting `in_rate` to `out_rate` through an
	/// `up`-times upsampled domain.
	///
	/// `attenuation_db` is the stopband attenuation and `transition` the width
	/// of the transition band as a fraction of the lower Nyquist frequency.
	/// The stopband starts at the lower Nyquist frequency, so everything that
	/// could alias is attenuated by at least `attenuation_db`.
	pub fn design(
		up: usize,
		in_rate: u32,
		out_rate: u32,
		attenuation_db: f64,
		transition: f64,
	) -> Result<Self> {
		let nyquist = f64::from(in_rate.min(out_rate)) / 2.0;
		let high_rate = f64::from(in_rate) * up as f64;
		let width = transition * nyquist;
		// -6 dB point, in cycles per sample of the upsampled signal
		let cutoff = (nyquist - width / 2.0) / high_rate;

		// Kaiser's estimate of the filter length for the requested transition width
		let length = (attenuation_db - 7.95) / (2.285 * 2.0 * PI * width / high_rate);
		let mut taps = (length / up as f64).ceil().max(2.0) as usize;
		if taps % 2 == 1 {
			// an even tap count puts the filter center on a multiple of `up`
			taps += 1;
		}
		let total = up
			.checked_mul(taps)
			.filter(|n| *n <= MAX_COEFFICIENTS)
			.ok_or(Message::Other("sample rate ratio is too complex, use a common sample rate"))?;

		let beta = kaiser_beta(attenuation_db);
		let beta_norm = bessel_i0(beta);
		let center = (total / 2) as f64;

		let mut prototype = Vec::with_capacity(total);
		for m in 0..total {
			let d = m as f64 - center;
			let x = 2.0 * cutoff * d;
			let sinc = if d == 0.0 { 1.0 } else { (PI * x).sin() / (PI * x) };
			let r = d / center;
			let window = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / beta_norm;
			prototype.push(2.0 * cutoff * sinc * window);
		}

		// Each phase is scaled to sum to exactly 1, so a constant input comes out
		// unchanged whatever the output phase.
		let mut coefficients = vec![0.0; total];
		for phase in 0..up {
			let sum: f64 = (0..taps).map(|j| prototype[j * up + phase]).sum();
			for t in 0..taps {
				coefficients[phase * taps + t] = prototype[(taps - 1 - t) * up + phase] / sum;
			}
		}

		Ok(Self { phases: up, taps, coefficients })
	}

	pub fn phases(&self) -> usize {
		self.phases
	}

	pub fn taps(&self) -> usize {
		self.taps
	}

	/// Coefficients of one phase, ready for a dot product with a forward window.
	pub fn phase(&self, phase: usize) -> &[f64] {
		&self.coefficients[phase * self.taps..(phase + 1) * self.taps]
	}
}

fn kaiser_beta(attenuation_db: f64) -> f64 {
	if attenuation_db > 50.0 {
		0.1102 * (attenuation_db - 8.7)
	} else if attenuation_db > 21.0 {
		0.5842 * (attenuation_db - 21.0).powf(0.4) + 0.07886 * (attenuation_db - 21.0)
	} else {
		0.0
	}
}

/// Modified Bessel function of the first kind, order 0 (power series).
fn bessel_i0(x: f64) -> f64 {
	let half = x / 2.0;
	let mut term = 1.0;
	let mut sum = 1.0;
	let mut k = 1.0;
	while term > sum * 1e-18 {
		term *= (half / k) * (half / k);
		sum += term;
		k += 1.0;
	}
	sum
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_phase_has_unity_dc_gain() {
		let bank = FilterBank::design(160, 44_100, 48_000, 100.0, 0.05).unwrap();
		assert_eq!(bank.phases(), 160);
		assert_eq!(bank.taps() % 2, 0);
		for phase in 0..bank.phases() {
			let sum: f64 = bank.phase(phase).iter().sum();
			assert!((sum - 1.0).abs() < 1e-12, "phase {phase}: {sum}");
		}
	}

	#[test]
	fn bessel_matches_known_values() {
		assert!((bessel_i0(0.0) - 1.0).abs() < 1e-15);
		assert!((bessel_i0(1.0) - 1.266_065_877_752_008).abs() < 1e-12);
		assert!((bessel_i0(5.0) - 27.239_871_823_604_44).abs() < 1e-9);
	}

	#[test]
	fn absurd_ratios_are_rejected() {
		assert!(FilterBank::design(44_123, 44_100, 44_123, 100.0, 0.05).is_err());
	}
}
