//! A DC current at an operating point.

use crate::Tolerance;

/// A DC current, in amps.
#[derive(Debug, Clone, Copy)]
pub struct Current {
    amps: f64,
}

impl Current {
    pub(crate) fn new(amps: f64) -> Self {
        Self { amps }
    }

    /// The value in amps.
    pub fn amps(&self) -> f64 {
        self.amps
    }

    /// True if the current is within `tolerance` of `expected` amps.
    pub fn near(&self, expected: f64, tolerance: Tolerance) -> bool {
        (self.amps - expected).abs() <= tolerance.band(expected)
    }
}

impl std::fmt::Display for Current {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::analysis::si(self.amps, "A"))
    }
}
