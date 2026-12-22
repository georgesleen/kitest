//! Running netlists through the `ngspice` binary.

use std::path::Path;

use super::exit_reason;
use super::raw::{self, RawTable};
use crate::stimulus::{AcSupply, inject, inject_tran, injected};
use crate::{
    Ac, Backend, DcSupply, OperatingPoint, Spectra, Tran, TranSource, Transient,
};

/// The start of the ngspice warning that names a node with no DC solution.
const SINGULAR_WARNING: &str = "singular matrix:  check node ";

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
        Ok(operating_point(self.run_raw(&deck, "op")?)?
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
        Ok(transient(self.run_raw(&deck, &tran_command(&params))?)?
            .with_inputs(inputs))
    }

    fn run_ac(
        &self,
        netlist: &str,
        supplies: &[AcSupply],
        params: Ac,
    ) -> Result<Spectra, NgspiceError> {
        let deck = inject(netlist, supplies);
        spectra(self.run_raw(&deck, &ac_command(&params))?)
    }
}

impl Ngspice {
    /// The program this backend launches.
    pub(super) fn binary(&self) -> &str {
        &self.binary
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
        if !output.status.success() {
            return Err(NgspiceError::Exec {
                code: output.status.code(),
                stderr: stderr.into_owned(),
            });
        }
        let floating = singular_nodes(&stderr);
        if !floating.is_empty() {
            return Err(NgspiceError::Floating { nodes: floating });
        }

        let raw =
            std::fs::read_to_string(&raw_path).map_err(NgspiceError::Io)?;
        parse_table(&raw)
    }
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

    #[error(
        "the circuit has no DC solution: no DC path to ground from {}; drive \
         these nodes from the test, or connect them in the schematic",
        nodes.join(", ")
    )]
    Floating { nodes: Vec<String> },

    #[error("could not parse ngspice rawfile: {0}")]
    Parse(String),
}

/// Each node ngspice names in a singular-matrix warning, once, in order.
fn singular_nodes(stderr: &str) -> Vec<String> {
    let mut nodes: Vec<String> = Vec::new();
    for line in stderr.lines() {
        if let Some((_, node)) = line.split_once(SINGULAR_WARNING) {
            let node = node.trim().to_owned();
            if !nodes.contains(&node) {
                nodes.push(node);
            }
        }
    }
    nodes
}

fn build_deck(netlist: &str, directive: &str, raw_path: &Path) -> String {
    format!(
        "{netlist}\n.control\n{directive}\nset filetype=ascii\nwrite {raw}\n.endc\n.end\n",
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

fn parse_table(raw: &str) -> Result<RawTable, NgspiceError> {
    raw::parse_table(raw).map_err(NgspiceError::Parse)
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
        assert!(deck.contains("* t\nv1 a 0 dc 1\n"));
        assert!(deck.contains("\nop\n"));
        assert!(deck.contains("\nset filetype=ascii\n"));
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

    #[test]
    fn singular_matrix_warnings_name_each_floating_node_once() {
        let stderr = "Warning: singular matrix:  check node /a\n\n\
                      Note: Starting dynamic gmin stepping\n\
                      Warning: singular matrix:  check node /a\n\
                      Warning: singular matrix:  check node b\n";
        assert_eq!(singular_nodes(stderr), ["/a", "b"]);
        assert!(singular_nodes("Note: Starting source stepping\n").is_empty());
    }
}
