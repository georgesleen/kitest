//! The gain around a feedback loop, measured with the loop closed.

use std::collections::BTreeMap;

use num_complex::Complex64;

use crate::kicad::node_name;
use crate::stimulus::AcSupply;
use crate::{Ac, Backend, DcSupply, Spectra};

/// The node that holds the result of [`Backend::run_loop_gain`].
pub const LOOP_GAIN: &str = "loop_gain";

/// The nodes that read the voltage at the cut's input, and the current
/// through the cut from its input to its output.
const INPUT_VOLTAGE: &str = "kitest_loop_v";
const CUT_CURRENT: &str = "kitest_loop_i";

/// Where a feedback loop is cut: two nodes that only the loop joins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopCut {
    /// The node where the loop's signal arrives at the cut.
    pub output: String,
    /// The node where the loop's signal goes on from the cut.
    pub input: String,
}

/// The unit stimulus of one sweep.
#[derive(Clone, Copy)]
enum Injection {
    /// Raises the input above the output.
    Voltage,
    /// Flows into the input.
    Current,
}

impl LoopCut {
    /// `netlist` with the cut joined at DC, and driven by `injection`.
    fn deck(&self, netlist: &str, injection: Injection) -> String {
        let (volts, amps) = match injection {
            Injection::Voltage => (1, 0),
            Injection::Current => (0, 1),
        };
        let output = node_name(&self.output);
        let input = node_name(&self.input);
        format!(
            "{netlist}\n\
             V{CUT_CURRENT} {input} {output} dc 0 ac {volts}\n\
             I{CUT_CURRENT} 0 {input} dc 0 ac {amps}\n\
             E{INPUT_VOLTAGE} {INPUT_VOLTAGE} 0 {input} 0 1\n\
             H{CUT_CURRENT} {CUT_CURRENT} 0 V{CUT_CURRENT} 1"
        )
    }
}

/// The loop gain at `cut` of `netlist` on `backend`, as [`LOOP_GAIN`].
///
/// This is Middlebrook's double injection: with `v` the input voltage under
/// voltage injection and `i` the cut current under current injection,
/// `1 / (1 + T) = v + 1 - i`.
pub(super) fn run<B: Backend + ?Sized>(
    backend: &B,
    netlist: &str,
    supplies: &[DcSupply],
    params: Ac,
    cut: &LoopCut,
) -> Result<Spectra, B::Error> {
    let supplies: Vec<AcSupply> = supplies.iter().map(AcSupply::from).collect();
    let sweep = |injection| {
        backend.run_ac(&cut.deck(netlist, injection), &supplies, params)
    };
    let (voltage, current) =
        (sweep(Injection::Voltage)?, sweep(Injection::Current)?);
    let read = |spectra: &Spectra, node| {
        let response = spectra.node(node).expect("the deck drives this node");
        (response.frequency().to_vec(), response.values().to_vec())
    };
    let (frequency, volts) = read(&voltage, INPUT_VOLTAGE);
    let (_, amps) = read(&current, CUT_CURRENT);
    let gain = volts
        .iter()
        .zip(&amps)
        .map(|(v, i)| (v + 1.0 - i).inv() - Complex64::ONE)
        .collect();
    Ok(Spectra::new(
        frequency,
        BTreeMap::from([(LOOP_GAIN.to_owned(), gain)]),
    ))
}
