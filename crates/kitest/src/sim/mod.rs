//! The simulation backend seam.

mod deck;
mod diagnosis;
mod loop_gain;
mod ltspice;
mod ngspice;
mod raw;
mod session;

pub use deck::Location;
pub use loop_gain::{LOOP_GAIN, LoopCut};
pub use ltspice::{Ltspice, LtspiceError};
pub use ngspice::{Ngspice, NgspiceError};
pub use session::{Drive, Session, SessionError};

use crate::{
    Ac, DcSupply, OperatingPoint, Spectra, Tran, TranSource, Transient,
    stimulus::AcSupply,
};

/// A SPICE engine kitest can drive. Netlists carry no analysis directive of their
/// own; the analysis called supplies it and decides the result type.
pub trait Backend {
    type Error: std::error::Error + 'static;

    /// DC operating point.
    fn run_op(
        &self,
        netlist: &str,
        supplies: &[DcSupply],
    ) -> Result<OperatingPoint, Self::Error>;

    /// Transient analysis.
    fn run_tran(
        &self,
        netlist: &str,
        sources: &[TranSource],
        params: Tran,
    ) -> Result<Transient, Self::Error>;

    /// Small-signal AC sweep.
    fn run_ac(
        &self,
        netlist: &str,
        supplies: &[AcSupply],
        params: Ac,
    ) -> Result<Spectra, Self::Error>;

    /// The gain around a negative feedback loop as [`LOOP_GAIN`], at the
    /// closed loop's operating point. The loop is unstable at -1.
    ///
    /// The netlist must leave `cut` open. The impedances on its two sides do
    /// not change the result, but the loop's signal must go one way only.
    fn run_loop_gain(
        &self,
        netlist: &str,
        supplies: &[DcSupply],
        params: Ac,
        cut: &LoopCut,
    ) -> Result<Spectra, Self::Error> {
        loop_gain::run(self, netlist, supplies, params, cut)
    }
}

/// Describe a failed child process's exit for an error message.
pub(crate) fn exit_reason(code: Option<i32>) -> String {
    match code {
        Some(code) => format!("exit status {code}"),
        None => "killed by a signal".to_owned(),
    }
}
