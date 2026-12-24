//! Simulation outputs and the assertions over them.

mod check;
mod current;
mod frequency;
mod response;
mod signal;
mod spectrum;
mod tolerance;
mod tone;
mod voltage;

pub use check::Check;
pub(crate) use check::si;
pub use current::Current;
pub use frequency::Frequency;
pub use kitest_measure::{ComplexHz, PoleZero};
pub use response::Response;
pub use signal::{NoCrossing, Signal};
pub use tolerance::Tolerance;
pub use tone::Tone;
pub use voltage::Voltage;

use std::collections::BTreeMap;
use std::ops::Sub;

use kitest_scope::{AcTrace, Capture, Data, Trace};

use num_complex::Complex64;

/// DC operating-point voltages, one value per node, and the current each
/// injected supply delivers.
#[derive(Debug)]
pub struct OperatingPoint {
    voltages: BTreeMap<String, f64>,
    /// Branch current of each voltage source by lowercase element name, in
    /// SPICE's sign: positive into the source's positive terminal.
    branches: BTreeMap<String, f64>,
    /// The element name of the injected supply on each node.
    supplies: BTreeMap<String, String>,
}

impl OperatingPoint {
    pub(crate) fn new(
        voltages: BTreeMap<String, f64>,
        branches: BTreeMap<String, f64>,
    ) -> Self {
        Self {
            voltages,
            branches,
            supplies: BTreeMap::new(),
        }
    }

    /// This operating point, with `supplies` naming the element of the
    /// supply on each node.
    pub(crate) fn with_supplies(
        mut self,
        supplies: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        self.supplies = supplies
            .into_iter()
            .map(|(node, element)| (key(&node), element.to_lowercase()))
            .collect();
        self
    }

    /// The current that the supply on `node` delivers into the circuit, or
    /// `None` if no injected supply drives that node.
    pub fn supply(&self, node: &str) -> Option<Current> {
        let element = self.supplies.get(&key(node))?;
        Some(Current::new(-*self.branches.get(element)?))
    }

    /// DC voltage at `node`, a SPICE node or schematic net name, or `None`
    /// if that node is absent.
    pub fn node(&self, node: &str) -> Option<Voltage> {
        Some(Voltage::new(self.voltages.get(&key(node)).copied()?))
    }

    /// DC voltage of `positive` above `negative`, or `None` if either node is
    /// absent.
    pub fn between(&self, positive: &str, negative: &str) -> Option<Voltage> {
        let (positive, negative) = (self.node(positive)?, self.node(negative)?);
        Some(Voltage::new(positive.volts() - negative.volts()))
    }

    /// The node names present in the result.
    pub fn nodes(&self) -> Vec<&str> {
        self.voltages.keys().map(String::as_str).collect()
    }
}

/// Node waveforms from a transient analysis, over a shared time axis.
#[derive(Debug)]
pub struct Transient {
    time: Vec<f64>,
    signals: BTreeMap<String, Vec<f64>>,
    inputs: Vec<String>,
    relaxed_tolerance: Option<f64>,
}

impl Transient {
    pub(crate) fn new(
        time: Vec<f64>,
        signals: BTreeMap<String, Vec<f64>>,
    ) -> Self {
        Self {
            time,
            signals,
            inputs: Vec::new(),
            relaxed_tolerance: None,
        }
    }

    pub(crate) fn with_relaxed_tolerance(mut self, amps: Option<f64>) -> Self {
        self.relaxed_tolerance = amps;
        self
    }

    /// What to know before trusting this run, or `None` if it converged at
    /// kitest's own tolerances.
    pub fn caution(&self) -> Option<String> {
        self.relaxed_tolerance.map(|amps| {
            format!(
                "the transient converged only with a current tolerance of {}; \
                 do not trust a smaller current, or a voltage that one sets",
                si(amps, "A")
            )
        })
    }

    pub(crate) fn with_inputs(mut self, inputs: Vec<String>) -> Self {
        self.inputs = inputs;
        self
    }

    /// Waveform at `node`, a SPICE node or schematic net name, or `None` if
    /// that node is absent.
    pub fn node(&self, node: &str) -> Option<Signal<'_>> {
        Some(Signal::new(&self.time, self.signals.get(&key(node))?))
    }

    /// Waveform of `positive` above `negative`, or `None` if either node is
    /// absent.
    pub fn between(
        &self,
        positive: &str,
        negative: &str,
    ) -> Option<Signal<'_>> {
        let (positive, negative) = (self.node(positive)?, self.node(negative)?);
        Some(Signal::new(
            &self.time,
            difference(positive.values(), negative.values()),
        ))
    }

    /// The time axis and `node`'s values, consuming the result, or `None`
    /// if that node is absent.
    pub(crate) fn into_node(
        mut self,
        node: &str,
    ) -> Option<(Vec<f64>, Vec<f64>)> {
        let values = self.signals.remove(&key(node))?;
        Some((self.time, values))
    }

    /// The node names present in the result.
    pub fn nodes(&self) -> Vec<&str> {
        self.signals.keys().map(String::as_str).collect()
    }

    /// Every node's waveform as a scope capture named `name`.
    pub fn capture(&self, name: impl Into<String>) -> Capture {
        let mut capture = Capture::new(
            name,
            Data::Transient {
                time: self.time.clone(),
                traces: self
                    .signals
                    .iter()
                    .map(|(name, values)| Trace {
                        name: name.clone(),
                        values: values.clone(),
                    })
                    .collect(),
            },
        );
        capture.inputs = self.inputs.clone();
        capture
    }
}

/// Frequency-domain responses from an AC analysis.
#[derive(Debug)]
pub struct Spectra {
    frequency: Vec<f64>,
    signals: BTreeMap<String, Vec<Complex64>>,
}

impl Spectra {
    pub(crate) fn new(
        frequency: Vec<f64>,
        signals: BTreeMap<String, Vec<Complex64>>,
    ) -> Self {
        Self { frequency, signals }
    }

    /// Response at `node`, a SPICE node or schematic net name, or `None` if
    /// that node is absent.
    pub fn node(&self, node: &str) -> Option<Response<'_>> {
        Some(Response::new(
            &self.frequency,
            self.signals.get(&key(node))?,
        ))
    }

    /// Response of `positive` above `negative`, or `None` if either node is
    /// absent.
    pub fn between(
        &self,
        positive: &str,
        negative: &str,
    ) -> Option<Response<'_>> {
        let (positive, negative) = (self.node(positive)?, self.node(negative)?);
        Some(Response::new(
            &self.frequency,
            difference(positive.values(), negative.values()),
        ))
    }

    /// The node names present in the result.
    pub fn nodes(&self) -> Vec<&str> {
        self.signals.keys().map(String::as_str).collect()
    }

    /// Every node's response as a scope capture named `name`, for a Bode plot.
    pub fn capture(&self, name: impl Into<String>) -> Capture {
        Capture::new(
            name,
            Data::Ac {
                frequency: self.frequency.clone(),
                traces: self
                    .signals
                    .iter()
                    .map(|(name, values)| AcTrace {
                        name: name.clone(),
                        re: values.iter().map(|value| value.re).collect(),
                        im: values.iter().map(|value| value.im).collect(),
                    })
                    .collect(),
            },
        )
    }
}

/// Each of `values` less the one at its place in `others`.
fn difference<T: Copy + Sub<Output = T>>(values: &[T], others: &[T]) -> Vec<T> {
    values
        .iter()
        .zip(others)
        .map(|(value, other)| *value - *other)
        .collect()
}

/// The result key for `node`: ngspice lowercases node names, and a schematic
/// net name becomes its SPICE node the same way the netlist renames it.
pub fn node_key(node: &str) -> String {
    crate::kicad::node_name(node).to_lowercase()
}

pub(crate) fn key(node: &str) -> String {
    node_key(node)
}
