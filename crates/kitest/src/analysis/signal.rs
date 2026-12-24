//! Time-domain waveform view and its assertions.

use std::borrow::Cow;

use kitest_measure::Curve;

use super::check::si;
use crate::{Tolerance, Tone};

/// A signal that never passes a level in the direction asked for.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("the signal never {direction} through {level} after {start}{range}")]
pub struct NoCrossing {
    direction: &'static str,
    level: String,
    start: String,
    range: String,
}

/// A time-domain waveform: real values over a time axis.
pub struct Signal<'a> {
    time: &'a [f64],
    values: Cow<'a, [f64]>,
}

impl<'a> Signal<'a> {
    pub fn new(time: &'a [f64], values: impl Into<Cow<'a, [f64]>>) -> Self {
        Self {
            time,
            values: values.into(),
        }
    }

    /// The time axis, in seconds.
    pub fn time(&self) -> &[f64] {
        self.time
    }

    /// The sampled values.
    pub fn values(&self) -> &[f64] {
        &self.values
    }

    /// The strongest sinusoid in this waveform.
    pub fn dominant_tone(&self) -> Tone {
        super::spectrum::dominant_tone(self)
    }

    /// True if signal stays within `tolerance` of `target` over the last `window` seconds.
    pub fn settles_to(
        &self,
        target: f64,
        tolerance: Tolerance,
        window: f64,
    ) -> bool {
        self.worst_deviation(target, window)
            .is_some_and(|deviation| deviation <= tolerance.band(target))
    }

    /// The largest distance from `target` over the last `window` seconds, or
    /// `None` when the signal is shorter than `window`.
    pub fn worst_deviation(&self, target: f64, window: f64) -> Option<f64> {
        let (&first, &last) = (self.time.first()?, self.time.last()?);
        if last - first < window {
            return None;
        }
        self.curve().worst_deviation(target, last - window..=last)
    }

    /// Peak value above `target`, as a fraction of `target`.
    pub fn overshoot(&self, target: f64) -> f64 {
        self.curve()
            .overshoot(target, f64::NEG_INFINITY..=f64::INFINITY)
            .unwrap_or(f64::NAN)
    }

    /// Clamped `(start, end)` window over the signal's time axis, or `None`
    /// when the signal is empty or the window is invalid (`end < start`).
    pub fn window(
        &self,
        start: Option<f64>,
        end: Option<f64>,
    ) -> Option<(f64, f64)> {
        let (&first, &last) = (self.time.first()?, self.time.last()?);
        let lo = start.unwrap_or(first).max(first);
        let hi = end.unwrap_or(last).min(last);
        (lo <= hi).then_some((lo, hi))
    }

    /// Minimum and maximum values within `[start, end]` (defaulting to the
    /// full time span), or `None` when no samples fall in the window.
    pub fn extrema(
        &self,
        start: Option<f64>,
        end: Option<f64>,
    ) -> Option<(f64, f64)> {
        let (lo, hi) = self.window(start, end)?;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for (&t, &v) in self.time.iter().zip(self.values.iter()) {
            if t >= lo && t <= hi {
                min = min.min(v);
                max = max.max(v);
            }
        }
        (min <= max).then_some((min, max))
    }

    /// When the signal first rises through `level` volts, in seconds,
    /// interpolated between samples. Looks from `start`, or from the first
    /// sample.
    pub fn rises_through(
        &self,
        level: f64,
        start: Option<f64>,
    ) -> Result<f64, NoCrossing> {
        self.crosses(level, start, true)
    }

    /// When the signal first falls through `level` volts, in seconds,
    /// interpolated between samples. Looks from `start`, or from the first
    /// sample.
    pub fn falls_through(
        &self,
        level: f64,
        start: Option<f64>,
    ) -> Result<f64, NoCrossing> {
        self.crosses(level, start, false)
    }

    fn crosses(
        &self,
        level: f64,
        start: Option<f64>,
        rising: bool,
    ) -> Result<f64, NoCrossing> {
        let from = start.unwrap_or(f64::NEG_INFINITY);
        self.curve()
            .crossings(level, from..=f64::INFINITY)
            .into_iter()
            .find(|crossing| crossing.rising == rising)
            .map(|crossing| crossing.x)
            .ok_or_else(|| {
                let first = self.time.first().copied().unwrap_or(0.0);
                NoCrossing {
                    direction: if rising { "rises" } else { "falls" },
                    level: si(level, "V"),
                    start: si(start.unwrap_or(first), "s"),
                    range: match self.extrema(start, None) {
                        Some((min, max)) => format!(
                            "; it stays between {} and {}",
                            si(min, "V"),
                            si(max, "V")
                        ),
                        None => "; it has no samples there".to_owned(),
                    },
                }
            })
    }

    fn curve(&self) -> Curve<'_> {
        Curve::new(self.time, &self.values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: [f64; 5] = [0.0, 1.0, 2.0, 3.0, 4.0];

    #[test]
    fn settles_when_tail_in_band() {
        let values = [0.0, 0.6, 0.97, 0.99, 1.0];
        let s = Signal::new(&TIME, &values);
        assert!(s.settles_to(1.0, Tolerance::abs(0.05), 2.0));
    }

    #[test]
    fn rejects_ringing_tail() {
        let values = [0.0, 0.6, 1.1, 0.9, 1.1];
        let s = Signal::new(&TIME, &values);
        assert!(!s.settles_to(1.0, Tolerance::abs(0.05), 2.0));
    }

    #[test]
    fn rejects_window_longer_than_data() {
        let values = [0.0, 0.6, 0.97, 0.99, 1.0];
        let s = Signal::new(&TIME, &values);
        assert!(!s.settles_to(1.0, Tolerance::abs(0.05), 10.0));
    }

    #[test]
    fn rejects_empty_signal() {
        let s = Signal::new(&[], &[]);
        assert!(!s.settles_to(1.0, Tolerance::abs(0.05), 1.0));
    }

    #[test]
    fn worst_deviation_is_the_largest_miss_inside_the_window() {
        let values = [5.0, 0.6, 1.1, 0.9, 1.05];
        let s = Signal::new(&TIME, &values);
        let worst = s.worst_deviation(1.0, 2.0).expect("window fits");
        assert!((worst - 0.1).abs() < 1e-9, "{worst}");
        assert_eq!(s.worst_deviation(1.0, 10.0), None);
    }

    #[test]
    fn an_edge_is_timed_between_samples_from_the_start() {
        let values = [0.0, 1.0, 0.0, 1.0, 0.0];
        let s = Signal::new(&TIME, &values);
        assert_eq!(s.rises_through(0.5, None), Ok(0.5));
        assert_eq!(s.falls_through(0.25, None), Ok(1.75));
        assert_eq!(s.rises_through(0.5, Some(1.0)), Ok(2.5));
    }

    #[test]
    fn a_level_never_crossed_is_an_error_with_the_range() {
        let values = [0.0, 1.0, 1.0, 1.0, 1.0];
        let s = Signal::new(&TIME, &values);
        let error = s.falls_through(0.5, Some(1.0)).unwrap_err().to_string();
        assert_eq!(
            error,
            "the signal never falls through 500 mV after 1 s; it stays \
             between 1 V and 1 V"
        );
        assert!(s.rises_through(0.5, Some(9.0)).is_err());
        assert!(Signal::new(&[], &[]).rises_through(0.5, None).is_err());
    }

    #[test]
    fn overshoot_measures_peak_above_target() {
        let values = [0.0, 1.2, 1.0];
        let s = Signal::new(&TIME[..3], &values);
        assert!((s.overshoot(1.0) - 0.2).abs() < 1e-9);
    }

    #[test]
    fn overshoot_zero_when_monotonic() {
        let values = [0.0, 0.5, 1.0];
        let s = Signal::new(&TIME[..3], &values);
        assert_eq!(s.overshoot(1.0), 0.0);
    }
}
