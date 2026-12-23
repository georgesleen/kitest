//! The simulation backend seam.

mod deck;
mod diagnosis;
mod ltspice;
mod ngspice;
mod raw;
mod session;

pub use deck::Location;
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
}

/// Describe a failed child process's exit for an error message.
pub(crate) fn exit_reason(code: Option<i32>) -> String {
    match code {
        Some(code) => format!("exit status {code}"),
        None => "killed by a signal".to_owned(),
    }
}
