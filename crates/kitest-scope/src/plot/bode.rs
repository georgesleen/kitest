//! The Bode view: each AC trace's magnitude and unwrapped phase against
//! frequency, on a log axis.

use kitest_measure::Bode;
use kitest_scope::AcTrace;

use super::measure::{
    MAGNITUDE as MAGNITUDE_MEASUREMENTS, PHASE as PHASE_MEASUREMENTS,
};
use super::{Channel, Quantity, Threshold, Unit, View};

/// The kind of a Bode view.
pub(super) const KIND: &str = "AC sweep";

/// The magnitude of unity gain, in decibels.
const UNITY_GAIN: Threshold = Threshold {
    level: 0.0,
    period: None,
};

/// The phase, in degrees, that phase margins are measured from.
pub(super) const INVERTED_DEGREES: f64 = -180.0;

/// The phase of an inverted response, in degrees, at every whole turn.
const INVERSION: Threshold = Threshold {
    level: INVERTED_DEGREES,
    period: Some(360.0),
};

/// The x axis: frequency, in hertz, on a log scale.
const FREQUENCY: Quantity = Quantity {
    name: "frequency",
    unit: Unit::Si("Hz"),
    log: true,
    threshold: None,
    measurements: &[],
};

/// A trace's magnitude channel, in decibels.
const MAGNITUDE: Quantity = Quantity {
    name: "magnitude",
    unit: Unit::Plain(" dB"),
    log: false,
    threshold: Some(UNITY_GAIN),
    measurements: MAGNITUDE_MEASUREMENTS,
};

/// A trace's phase channel, in degrees.
pub(super) const PHASE: Quantity = Quantity {
    name: "phase",
    unit: Unit::Plain("°"),
    log: false,
    threshold: Some(INVERSION),
    measurements: PHASE_MEASUREMENTS,
};

/// A magnitude pane above a phase pane, with one channel of each per trace
/// against `frequency` in hertz.
pub fn view(
    frequency: &[f64],
    traces: &[AcTrace],
    expectations: &[kitest_scope::Expectation],
) -> View {
    let mut magnitudes = Vec::new();
    let mut phases = Vec::new();
    for (index, trace) in traces.iter().enumerate() {
        let Bode {
            decades: x,
            magnitude_db: magnitude,
            phase_degrees: phase,
        } = Bode::new(frequency, &trace.re, &trace.im);
        magnitudes.push(Channel::new(
            &trace.name,
            index,
            MAGNITUDE,
            x.clone(),
            magnitude,
        ));
        phases.push(Channel::new(&trace.name, index, PHASE, x, phase));
    }
    let count = traces.len();
    let channels = magnitudes.into_iter().chain(phases).collect();
    View::new(
        KIND,
        FREQUENCY,
        channels,
        vec![(0..count).collect(), (count..2 * count).collect()],
        expectations,
    )
}
