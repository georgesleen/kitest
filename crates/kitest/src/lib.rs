//! Core types and the simulation backend seam for kitest.

mod analysis;
mod check;
mod config;
mod directives;
mod kicad;
mod models;
mod part;
mod sim;
mod stimulus;

pub use analysis::{
    Check, ComplexHz, Current, Frequency, NoCrossing, OperatingPoint, PoleZero,
    Response, Signal, Spectra, Tolerance, Tone, Transient, Voltage, node_key,
};
pub use check::{
    CheckError, ExpectError, Expectation, Outcome, Report, Waveform,
    check_project, parse_expectation,
};
pub use config::{CONFIG_FILE, Config, ConfigError};
pub use directives::{Ac, Sweep, Tran};
pub use kicad::{
    Actuation, Bench, BenchError, Component, Connections, Corner, Design,
    Deviations, Fault, FaultError, Faults, KicadError, LibraryId, LibraryPart,
    LibraryPin, Mating, Net, Netlist, NetlistError, Node, PartSettings, Pin,
    PinError, PinGroups, PinKind, Position, PositionError, Positions, Power,
    Probe, ProbeError, ProbeProblem, Rail, RailKind, Scope, SupplyError,
    SupplyProblem, Temperatures, Through, Transistor, VoltageOrigin,
    export_design, export_netlist,
};
pub use kitest_scope::{
    AcTrace, Capture, ComplexPoint, Data, Expectation as ScopeExpectation,
    FileError as ScopeFileError, PoleZeroTrace, Region, Trace, TraceError,
};
pub use models::{ModelEntry, ModelError, ModelKind, ModelLibrary};
pub use sim::{
    Backend, Drive, LOOP_GAIN, Location, LoopCut, Ltspice, LtspiceError,
    Ngspice, NgspiceError, Session, SessionError,
};
pub use stimulus::{AcSupply, DcSupply, Pulse, Sin, TranSource};
