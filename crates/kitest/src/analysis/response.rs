//! Frequency-domain response view and its assertions.

use std::borrow::Cow;

use num_complex::Complex64;

/// A frequency-domain response: complex values over a (real) frequency axis.
pub struct Response<'a> {
    frequency: &'a [f64],
    values: Cow<'a, [Complex64]>,
}

impl<'a> Response<'a> {
    /// Decibels per decade of amplitude ratio.
    const DB_PER_DECADE: f64 = 20.0;

    pub fn new(
        frequency: &'a [f64],
        values: impl Into<Cow<'a, [Complex64]>>,
    ) -> Self {
        Self {
            frequency,
            values: values.into(),
        }
    }

    /// The frequency axis, in Hz.
    pub fn frequency(&self) -> &[f64] {
        self.frequency
    }

    /// The complex response values.
    pub fn values(&self) -> &[Complex64] {
        &self.values
    }

    /// Index of the sweep point whose frequency is nearest `frequency` Hz.
    fn nearest(&self, frequency: f64) -> Option<usize> {
        (0..self.frequency.len()).min_by(|&a, &b| {
            (self.frequency[a] - frequency)
                .abs()
                .total_cmp(&(self.frequency[b] - frequency).abs())
        })
    }

    /// Gain in dB at the sweep point nearest `frequency`.
    pub fn gain_db_at(&self, frequency: f64) -> Option<f64> {
        let i = self.nearest(frequency)?;
        Some(Self::DB_PER_DECADE * self.values[i].norm().log10())
    }

    /// Phase in degrees at the sweep point nearest `frequency`.
    pub fn phase_deg_at(&self, frequency: f64) -> Option<f64> {
        let i = self.nearest(frequency)?;
        Some(self.values[i].arg().to_degrees())
    }

    /// Where the response falls through 0 dB, in Hz, and its phase margin
    /// there, in degrees.
    ///
    /// The response must be a loop gain whose feedback is unstable at -1.
    pub fn phase_margin(&self) -> Option<(f64, f64)> {
        let (re, im) = self.parts();
        let bode = kitest_measure::Bode::new(self.frequency, &re, &im);
        let (decades, margin) =
            kitest_measure::phase_margin(bode.magnitude(), bode.phase())?;
        Some((10f64.powf(decades), margin))
    }

    /// The real and the imaginary part of each value.
    fn parts(&self) -> (Vec<f64>, Vec<f64>) {
        self.values.iter().map(|value| (value.re, value.im)).unzip()
    }

    /// Extracts open-loop poles, zeros, and closed-loop poles (`1 + H(s) = 0`)
    /// in Hz (`s / 2π`) via rational Vector Fitting.
    pub fn pole_zero(
        &self,
        order: Option<usize>,
    ) -> Option<kitest_measure::PoleZero> {
        let (re, im) = self.parts();
        kitest_measure::pole_zero(self.frequency, &re, &im, order)
    }
}

#[cfg(test)]
mod tests {
    use kitest_scope::Region;

    use super::*;
    use crate::Check;

    const FREQ: [f64; 2] = [1.0, 10.0];

    #[test]
    fn gain_db_reads_nearest_point() {
        let values = [Complex64::new(1.0, 0.0), Complex64::new(0.1, 0.0)];
        let r = Response::new(&FREQ, &values);
        assert!((r.gain_db_at(1.0).unwrap()).abs() < 1e-9);
        assert!((r.gain_db_at(9.0).unwrap() + 20.0).abs() < 1e-9);
    }

    #[test]
    fn phase_deg_reads_angle() {
        let values = [Complex64::new(0.0, 1.0), Complex64::new(0.0, -1.0)];
        let r = Response::new(&FREQ, &values);
        assert!((r.phase_deg_at(1.0).unwrap() - 90.0).abs() < 1e-9);
        assert!((r.phase_deg_at(10.0).unwrap() + 90.0).abs() < 1e-9);
    }

    /// `gain` with a pole at each of `poles`, in Hz, over 1 Hz to 10 MHz.
    fn loop_gain(gain: f64, poles: &[f64]) -> (Vec<f64>, Vec<Complex64>) {
        (0..=700)
            .map(|step| {
                let frequency = 10f64.powf(f64::from(step) / 100.0);
                let value = poles
                    .iter()
                    .fold(Complex64::new(gain, 0.0), |value, pole| {
                        value / Complex64::new(1.0, frequency / pole)
                    });
                (frequency, value)
            })
            .unzip()
    }

    #[test]
    fn phase_margin_of_a_single_pole_is_ninety_degrees() {
        let (frequency, values) = loop_gain(1000.0, &[10.0]);
        let (crossover, margin) =
            Response::new(&frequency, &values).phase_margin().unwrap();
        assert!((crossover / 10_000.0 - 1.0).abs() < 1e-3, "{crossover} Hz");
        assert!((margin - 90.0).abs() < 0.1, "{margin} degrees");
    }

    #[test]
    fn phase_margin_check_holds_the_minimum_and_marks_the_crossover() {
        let (frequency, values) = loop_gain(1000.0, &[10.0, 10_000.0]);
        let response = Response::new(&frequency, &values);
        let (hertz, margin) = response.phase_margin().unwrap();
        for (minimum, passed) in [(margin - 1.0, true), (margin + 1.0, false)] {
            let check = Check::phase_margin(&response, minimum);
            assert_eq!(check.passed(), passed, "{check}");
            assert_eq!(
                check.expectations("loop")[0].region,
                Region::PhaseMargin {
                    crossover: Some(hertz),
                    minimum,
                }
            );
        }
    }

    #[test]
    fn a_loop_past_minus_180_degrees_has_a_negative_margin() {
        let (frequency, values) = loop_gain(1000.0, &[10.0, 100.0, 1000.0]);
        let response = Response::new(&frequency, &values);
        let (_, margin) = response.phase_margin().unwrap();
        assert!(margin < 0.0, "{margin} degrees");
        assert!(!Check::phase_margin(&response, 0.0).passed());
    }

    #[test]
    fn a_response_that_never_reaches_unity_fails_the_margin_check() {
        let (frequency, values) = loop_gain(0.5, &[10.0]);
        let response = Response::new(&frequency, &values);
        assert!(response.phase_margin().is_none());
        assert!(!Check::phase_margin(&response, 45.0).passed());
    }

    #[test]
    fn response_empty_is_none() {
        let r = Response::new(&[], &[]);
        assert!(r.gain_db_at(1.0).is_none());
        assert!(r.phase_margin().is_none());
    }
}
