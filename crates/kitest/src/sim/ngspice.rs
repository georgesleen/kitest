//! Running netlists through the `ngspice` binary.

use std::path::Path;

use super::deck::{Deck, Location};
use super::diagnosis::{abort, last_iteration, overflows, singular_nodes};
use super::exit_reason;
use super::raw::{self, RawTable};
use crate::stimulus::{AcSupply, inject, inject_tran, injected};
use crate::{
    Ac, Backend, DcSupply, OperatingPoint, Spectra, Tran, TranSource, Transient,
};

/// Makes a missing operating point a failure. ngspice otherwise ends its search
/// with a 10 us transient, and reports the state it reaches as the solution.
const NO_TRANSIENT_FALLBACK: &str = "optran 1 1 1 0 0 0";

/// Settles currents to 100 pA, not ngspice's 1 pA. Rounding alone leaves more
/// than 1 pA in the milliohm resistances of a power MOSFET at 20 V.
const CURRENT_TOLERANCE: &str = ".option abstol=1e-10";
/// The current tolerances, in amps, that a transient which stops partway is
/// tried again with. At a very short step, rounding in a power MOSFET's
/// capacitance is more current than [`CURRENT_TOLERANCE`].
const RELAXED_CURRENT_TOLERANCES: [f64; 3] = [1e-8, 1e-7, 1e-6];

/// How long a start-up runs before its end state is tried as an operating
/// point, in seconds, shortest first.
const START_UP_SECONDS: [f64; 3] = [20e-3, 1.0, 20.0];
/// Points printed over a start-up, which also bound its time step.
const START_UP_POINTS: f64 = 50.0;
/// Makes a start-up take time steps that its error estimate supports. The
/// default lets a step overrun the instant a regulator switches on.
const START_UP_OPTIONS: &str = ".option trtol=1";

pub struct Ngspice {
    binary: String,
}

impl Default for Ngspice {
    fn default() -> Self {
        Self {
            binary: "ngspice".into(),
        }
    }
}

impl Backend for Ngspice {
    type Error = NgspiceError;

    fn run_op(
        &self,
        netlist: &str,
        supplies: &[DcSupply],
    ) -> Result<OperatingPoint, NgspiceError> {
        let deck = inject(netlist, supplies);
        Ok(operating_point(self.run_from_dc(&deck, "op")?)?
            .with_supplies(injected(supplies)))
    }

    fn run_tran(
        &self,
        netlist: &str,
        sources: &[TranSource],
        params: Tran,
    ) -> Result<Transient, NgspiceError> {
        let deck = inject_tran(netlist, sources, params.step_seconds());
        let inputs = sources
            .iter()
            .filter(|source| source.is_time_varying())
            .map(|source| crate::node_key(source.node()))
            .collect();
        let (table, tolerance) =
            self.run_relaxing(&deck, &tran_command(&params))?;
        Ok(transient(table)?
            .with_inputs(inputs)
            .with_relaxed_tolerance(tolerance))
    }

    fn run_ac(
        &self,
        netlist: &str,
        supplies: &[AcSupply],
        params: Ac,
    ) -> Result<Spectra, NgspiceError> {
        let deck = inject(netlist, supplies);
        spectra(self.run_from_dc(&deck, &ac_command(&params))?)
    }
}

impl Ngspice {
    /// The program this backend launches.
    pub(super) fn binary(&self) -> &str {
        &self.binary
    }

    /// Run a transient `directive`, with a higher current tolerance if it
    /// stops partway. Returns that tolerance in amps if the run needed it.
    fn run_relaxing(
        &self,
        netlist: &str,
        directive: &str,
    ) -> Result<(RawTable, Option<f64>), NgspiceError> {
        let failure = match self.run_from_dc(netlist, directive) {
            Err(
                failure @ NgspiceError::NoConvergence { time: Some(_), .. },
            ) => failure,
            other => return other.map(|table| (table, None)),
        };
        RELAXED_CURRENT_TOLERANCES
            .into_iter()
            .find_map(|amps| {
                let relaxed = format!("{netlist}\n.option abstol={amps:e}");
                let table = self.run_from_dc(&relaxed, directive).ok()?;
                Some((table, Some(amps)))
            })
            .ok_or(failure)
    }

    /// Run a directive that needs the DC operating point of `netlist`,
    /// finding that point from a simulated start-up if it has to.
    fn run_from_dc(
        &self,
        netlist: &str,
        directive: &str,
    ) -> Result<RawTable, NgspiceError> {
        let failure = match self.run_raw(netlist, directive) {
            Err(failure @ NgspiceError::NoConvergence { time: None, .. }) => {
                failure
            }
            other => return other,
        };
        START_UP_SECONDS
            .iter()
            .find_map(|seconds| {
                let guess = self.start_up(netlist, *seconds).ok()?;
                self.run_raw(&format!("{netlist}\n{guess}"), directive).ok()
            })
            .ok_or(failure)
    }

    /// The node voltages `seconds` after every supply of `netlist` steps on
    /// with its capacitors empty, as the first guess of a DC solution.
    fn start_up(
        &self,
        netlist: &str,
        seconds: f64,
    ) -> Result<String, NgspiceError> {
        let step = seconds / START_UP_POINTS;
        let table = self.run_raw(
            &format!("{netlist}\n{START_UP_OPTIONS}"),
            &format!("tran {step} {seconds} uic"),
        )?;
        let voltages =
            raw::last_voltages(table).map_err(NgspiceError::Parse)?;
        Ok(voltages
            .iter()
            .map(|(node, volts)| format!(".nodeset v({node})={volts:e}\n"))
            .collect())
    }

    /// Run one `.control` directive and parse the raw file it writes.
    fn run_raw(
        &self,
        netlist: &str,
        directive: &str,
    ) -> Result<RawTable, NgspiceError> {
        let dir = tempfile::tempdir().map_err(NgspiceError::Io)?;
        let deck_path = dir.path().join("deck.cir");
        let raw_path = dir.path().join("out.raw");

        std::fs::write(&deck_path, build_deck(netlist, directive, &raw_path))
            .map_err(NgspiceError::Io)?;

        let output = std::process::Command::new(&self.binary)
            .arg("-b")
            .arg(&deck_path)
            .output()
            .map_err(|source| spawn_error(&self.binary, source))?;

        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let solved = output.status.success();
        if let Some(failure) = unsolved(netlist, solved, &stderr, &stdout) {
            return Err(failure);
        }
        if !solved {
            return Err(NgspiceError::Exec {
                code: output.status.code(),
                stderr: stderr.into_owned(),
            });
        }

        let raw = std::fs::read(&raw_path).map_err(NgspiceError::Io)?;
        raw::parse_binary_table(&raw).map_err(NgspiceError::Parse)
    }
}

/// Why `netlist` has no solution, if that is what ngspice printed.
///
/// A singular matrix that ngspice recovered from, so that it `solved` the
/// circuit, matters only if a node floats.
fn unsolved(
    netlist: &str,
    solved: bool,
    stderr: &str,
    stdout: &str,
) -> Option<NgspiceError> {
    let singular = singular_nodes(stderr);
    let abort = abort(stderr);
    if singular.is_empty() && abort.is_none() {
        return None;
    }
    let deck = Deck::read(netlist);
    let floating: Vec<Location> = singular
        .iter()
        .filter(|name| deck.floats(name))
        .map(|name| deck.locate(name))
        .collect();
    if !floating.is_empty() {
        return Some(NgspiceError::Floating { nodes: floating });
    }
    match abort {
        Some(abort) => Some(NgspiceError::NoConvergence {
            time: abort.time,
            at: suspects(&deck, abort.blamed, stderr, stdout),
        }),
        None if solved => None,
        None => Some(NgspiceError::Singular {
            nodes: singular.iter().map(|name| deck.locate(name)).collect(),
        }),
    }
}

/// Where to look for what kept `deck` from converging, best evidence first.
///
/// ngspice blames the first element it evaluates once a value is not a number,
/// so `blamed` counts only while every value is one.
fn suspects(
    deck: &Deck,
    blamed: Option<String>,
    stderr: &str,
    stdout: &str,
) -> Vec<Location> {
    let last = last_iteration(stdout);
    let mut suspects: Vec<Location> = overflows(stderr)
        .into_iter()
        .chain(blamed.filter(|_| !last.not_a_number))
        .map(|name| deck.locate(&name))
        .collect();
    suspects.dedup();
    if suspects.is_empty() && !last.not_a_number {
        suspects = deck.owners(&last.unsettled);
    }
    suspects
}

/// Classify a failure to launch the ngspice `program`.
pub(super) fn spawn_error(
    program: &str,
    source: std::io::Error,
) -> NgspiceError {
    let program = program.to_owned();
    if source.kind() == std::io::ErrorKind::NotFound {
        NgspiceError::NotInstalled { program, source }
    } else {
        NgspiceError::Spawn { program, source }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NgspiceError {
    #[error(
        "{program} was not found on PATH; install ngspice, or enter the nix dev shell"
    )]
    NotInstalled {
        program: String,
        #[source]
        source: std::io::Error,
    },

    #[error("could not launch {program}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },

    #[error("io error while running ngspice")]
    Io(#[source] std::io::Error),

    #[error("ngspice failed ({}):\n{stderr}", exit_reason(*code))]
    Exec { code: Option<i32>, stderr: String },

    /// Nodes that the netlist gives no DC path to ground.
    #[error(
        "the circuit has no DC solution: no DC path to ground from {}; drive \
         each node from the test, or connect it in the schematic",
        list(nodes)
    )]
    Floating { nodes: Vec<Location> },

    /// Nodes that no DC solution fixes, though the netlist connects them.
    #[error(
        "the circuit has no unique DC solution at {}; no connection \
         is missing, so look for a model there that leaves the node \
         undriven, and drive the node from the test",
        list(nodes)
    )]
    Singular { nodes: Vec<Location> },

    /// The solver found no solution that satisfies every model.
    #[error("{}", no_convergence(*time, at))]
    NoConvergence {
        /// Seconds into a transient, or `None` at the operating point.
        time: Option<f64>,
        /// Where to look first, which can be next to the cause.
        at: Vec<Location>,
    },

    #[error("could not parse ngspice rawfile: {0}")]
    Parse(String),
}

/// `locations` as one clause of a message.
fn list(locations: &[Location]) -> String {
    let texts: Vec<String> =
        locations.iter().map(Location::to_string).collect();
    texts.join("; ")
}

fn no_convergence(time: Option<f64>, at: &[Location]) -> String {
    let what = match time {
        Some(seconds) => {
            format!("the transient did not converge at {seconds:.4e} s")
        }
        None => "the circuit's operating point did not converge".to_owned(),
    };
    let place = if at.is_empty() {
        "Suspect a model with a step or a latch".to_owned()
    } else {
        format!("Look for a step or a latch in the models at {}", list(at))
    };
    format!("{what}. {place}")
}

/// `netlist` with kitest's solver settings and a control block that runs
/// `directive`. An `.option` line of the netlist overrides kitest's.
fn build_deck(netlist: &str, directive: &str, raw_path: &Path) -> String {
    let (title, body) = netlist.split_once('\n').unwrap_or((netlist, ""));
    format!(
        "{title}\n{CURRENT_TOLERANCE}\n{body}\n.control\n\
         {NO_TRANSIENT_FALLBACK}\n{directive}\nset filetype=binary\n\
         write {raw}\n.endc\n.end\n",
        raw = raw_path.display(),
    )
}

fn tran_command(params: &Tran) -> String {
    format!(
        "tran {} {} {}",
        params.step_seconds(),
        params.stop_seconds(),
        params.start_seconds()
    )
}

fn ac_command(params: &Ac) -> String {
    format!(
        "ac {} {} {} {}",
        params.sweep.keyword(),
        params.points,
        params.fstart,
        params.fstop,
    )
}

fn operating_point(table: RawTable) -> Result<OperatingPoint, NgspiceError> {
    raw::operating_point(table).map_err(NgspiceError::Parse)
}

fn transient(table: RawTable) -> Result<Transient, NgspiceError> {
    raw::transient(table).map_err(NgspiceError::Parse)
}

fn spectra(table: RawTable) -> Result<Spectra, NgspiceError> {
    raw::spectra(table).map_err(NgspiceError::Parse)
}

#[cfg(test)]
mod tests {
    use num_complex::Complex64;

    use super::*;
    use crate::{Sweep, Tolerance};

    const PARSE_EPS: Tolerance = Tolerance::Abs(1e-12);

    const TRANSIENT: &str = "\
Title: synthetic
Plotname: Transient Analysis
Flags: real
No. Variables: 2
No. Points: 2
Variables:
 0 time time
 1 v(out) voltage
Values:
 0 0.0
 1.0
 1 1.0e-3
 2.0
";

    const AC: &str = "\
Title: synthetic
Plotname: AC Analysis
Flags: complex
No. Variables: 2
No. Points: 2
Variables:
 0 frequency frequency
 1 v(out) voltage
Values:
 0 1.0,0.0
 0.6,-0.8
 1 10.0,0.0
 0.3,-0.4
";

    fn fixture(name: &str) -> String {
        let path =
            format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(path).unwrap()
    }

    fn assert_parse_err(raw: &str, needle: &str) {
        let err = parse_table(raw).expect_err("expected parse failure");
        let msg = err.to_string();
        assert!(
            msg.contains(needle),
            "error {msg:?} did not mention {needle:?}"
        );
    }

    fn parse_table(raw: &str) -> Result<RawTable, NgspiceError> {
        raw::parse_table(raw).map_err(NgspiceError::Parse)
    }

    #[test]
    fn parses_op_point() {
        let table =
            parse_table(&fixture("voltage-divider/divider.raw")).unwrap();
        let op = operating_point(table).unwrap();
        assert!(op.node("vin").unwrap().near(5.0, PARSE_EPS));
        assert!(op.node("vout").unwrap().near(2.5, PARSE_EPS));
        assert!(op.node("nope").is_none());
    }

    #[test]
    fn reshapes_multiple_points() {
        let out = transient(parse_table(TRANSIENT).unwrap()).unwrap();
        let out = out.node("out").expect("node present");
        assert_eq!(out.time(), &[0.0, 1.0e-3]);
        assert_eq!(out.values(), &[1.0, 2.0]);
    }

    #[test]
    fn parses_complex_ac() {
        let spectra = spectra(parse_table(AC).unwrap()).unwrap();
        let out = spectra.node("out").expect("response present");
        assert_eq!(out.frequency(), &[1.0, 10.0]);
        assert_eq!(out.values()[0], Complex64::new(0.6, -0.8));
    }

    #[test]
    fn rejects_wrong_domain_plotname() {
        // A transient raw file handed to the operating-point interpreter.
        let err = operating_point(parse_table(TRANSIENT).unwrap())
            .expect_err("wrong plotname");
        assert!(err.to_string().contains("Operating Point"));
    }

    #[test]
    fn rejects_transient_without_time_axis() {
        let raw = "\
Plotname: Transient Analysis
Flags: real
No. Variables: 1
No. Points: 1
Variables:
 0 v(out) voltage
Values:
 0 1.0
";
        let err = transient(parse_table(raw).unwrap())
            .expect_err("missing time axis");
        assert!(err.to_string().contains("time axis"));
    }

    #[test]
    fn rejects_missing_variable_count() {
        assert_parse_err(
            "Plotname: Operating Point\nVariables:\nValues:\n",
            "No. Variables",
        );
    }

    #[test]
    fn rejects_missing_values_section() {
        assert_parse_err(
            "Plotname: Operating Point\nNo. Variables: 1\nNo. Points: 1\nVariables:\n 0 v(out) voltage\n",
            "Values",
        );
    }

    #[test]
    fn rejects_point_count_mismatch() {
        let raw = "Plotname: Operating Point\nNo. Variables: 1\nNo. Points: 2\nVariables:\n 0 v(out) voltage\nValues:\n 0 1.0\n";
        assert_parse_err(raw, "expected");
    }

    #[test]
    fn rejects_non_numeric_value() {
        let raw = "Plotname: Operating Point\nNo. Variables: 1\nNo. Points: 1\nVariables:\n 0 v(out) voltage\nValues:\n 0 oops\n";
        assert_parse_err(raw, "bad value");
    }

    #[test]
    fn tran_command_renders() {
        assert_eq!(tran_command(&Tran::new(1e-3, 5e-3)), "tran 0.001 0.005 0");
    }

    #[test]
    fn tran_command_carries_the_start_time() {
        let params = Tran::new(1e-3, 5e-3).start(2e-3);
        assert_eq!(tran_command(&params), "tran 0.001 0.005 0.002");
    }

    #[test]
    fn ac_command_renders() {
        assert_eq!(
            ac_command(&Ac {
                sweep: Sweep::Dec,
                points: 10,
                fstart: 1.0,
                fstop: 1e6,
            }),
            "ac dec 10 1 1000000"
        );
    }

    #[test]
    fn build_deck_wraps_netlist() {
        let deck =
            build_deck("* t\nv1 a 0 dc 1\n", "op", Path::new("/tmp/out.raw"));
        assert!(deck.starts_with("* t\n"));
        assert!(deck.contains("\nv1 a 0 dc 1\n"));
        assert!(deck.contains("\nop\n"));
        assert!(deck.contains("\nset filetype=binary\n"));
        assert!(deck.contains("\nwrite /tmp/out.raw\n"));
        assert!(deck.contains("\n.endc\n"));
        assert!(deck.ends_with(".end\n"));
    }

    #[test]
    fn absent_ngspice_points_at_path() {
        let ngspice = Ngspice {
            binary: "kitest-no-such-ngspice".into(),
        };
        let err = ngspice.run_op("* t\n", &[]).expect_err("binary is absent");
        let message = err.to_string();
        assert!(matches!(err, NgspiceError::NotInstalled { .. }), "{err:?}");
        assert!(message.contains("kitest-no-such-ngspice"), "{message}");
        assert!(message.contains("PATH"), "{message}");
    }

    #[test]
    fn failed_run_reports_exit_status_without_option_debug() {
        let message = NgspiceError::Exec {
            code: Some(1),
            stderr: "boom".into(),
        }
        .to_string();
        assert!(message.contains("exit status 1"), "{message}");
        assert!(!message.contains("Some("), "{message}");
    }

    /// U3's model steps as its own output crosses 1 V, so it has no solution.
    const STEP: &str = "* step\n\
        * part: U3 | /Buck/ | TPS54160\n\
        XU3 in 0 stepped\n\
        * end of parts\n\
        .subckt stepped p g\n\
        B_lat x g V = v(p) > 2 ? (v(x) > 1 ? 0 : 3) : 0\n\
        R1 x g 1k\n\
        .ends\n";

    #[test]
    fn a_singular_node_the_netlist_connects_is_not_called_floating() {
        let stderr = "Warning: singular matrix:  check node in\n";
        let error = unsolved(STEP, false, stderr, "").expect("reported");
        assert!(matches!(error, NgspiceError::Singular { .. }), "{error}");
        let message = error.to_string();
        assert!(message.contains("U3 (TPS54160, sheet Buck)"), "{message}");
    }

    #[test]
    fn a_singular_node_ngspice_recovered_from_is_no_failure() {
        let stderr = "Warning: singular matrix:  check node in\n";
        assert!(unsolved(STEP, true, stderr, "").is_none());
    }

    #[test]
    fn a_convergence_failure_names_the_part_and_the_time() {
        let stderr = "doAnalyses: TRAN:  Timestep too small; time = 0.0004, \
                      timestep = 1.25e-18: trouble with node \"xu3.x\"\n";
        let message = unsolved(STEP, false, stderr, "")
            .expect("reported")
            .to_string();
        assert!(message.contains("4.0000e-4 s"), "{message}");
        assert!(
            message.contains("U3 (TPS54160, sheet Buck), at x in its model"),
            "{message}"
        );
    }

    #[test]
    fn blame_laid_on_a_value_that_is_not_a_number_is_dropped() {
        let stderr = "Error: 9e+156, 2 out of range for ^\n    \
                      in line b.xu3.b_lat\n\
                      doAnalyses: OP:  Timestep too small; \
                      trouble with node \"in\"\n";
        let stdout = "Last Node Voltages\nin  -nan  -nan\n";
        let message =
            unsolved(STEP, false, stderr, stdout).unwrap().to_string();
        assert!(message.contains("at b_lat in its model"), "{message}");
        assert!(!message.contains("node in"), "{message}");
    }

    #[test]
    fn a_floating_node_explains_a_failure_to_converge() {
        let netlist = "* island\nR1 a b 1k\nXU3 in 0 stepped\n";
        let stderr = "Warning: singular matrix:  check node b\n\
                      doAnalyses: OP:  Timestep too small; \
                      trouble with node \"in\"\n";
        let error = unsolved(netlist, false, stderr, "").expect("reported");
        assert!(matches!(error, NgspiceError::Floating { .. }), "{error}");
    }

    #[test]
    fn other_failures_are_left_to_the_exit_status() {
        assert!(
            unsolved(STEP, false, "Error: unknown subckt: xu3\n", "").is_none()
        );
    }
}
