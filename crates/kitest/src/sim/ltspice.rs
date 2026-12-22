//! Running netlists through the `ltspice` binary in batch ASCII mode.
//!
//! Enables running LTspice-encrypted vendor models (e.g. onsemi, ADI) and
//! unencrypted PSpice vendor models (e.g. TI) through the standard [`Backend`]
//! interface.

use super::exit_reason;
use super::raw::{
    RawTable, decode_text, operating_point, parse_table, spectra, transient,
};
use crate::stimulus::{AcSupply, inject, inject_tran, injected};
use crate::{
    Ac, Backend, DcSupply, OperatingPoint, Spectra, Tran, TranSource, Transient,
};

pub struct Ltspice {
    binary: String,
}

impl Default for Ltspice {
    fn default() -> Self {
        Self {
            binary: "ltspice".into(),
        }
    }
}

impl Ltspice {
    /// Use an explicit `ltspice` executable path instead of looking up `ltspice` on PATH.
    pub fn with_binary(binary: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
        }
    }

    fn run_raw(
        &self,
        netlist: &str,
        directive: &str,
    ) -> Result<RawTable, LtspiceError> {
        let dir = tempfile::tempdir().map_err(LtspiceError::Io)?;
        let deck_path = dir.path().join("deck.cir");
        let raw_path = dir.path().join("deck.raw");
        let log_path = dir.path().join("deck.log");

        std::fs::write(&deck_path, build_deck(netlist, directive))
            .map_err(LtspiceError::Io)?;

        let output = std::process::Command::new(&self.binary)
            .arg("-ascii")
            .arg("-b")
            .arg("deck.cir")
            .current_dir(dir.path())
            .output()
            .map_err(|source| spawn_error(&self.binary, source))?;

        if !output.status.success() || !raw_path.exists() {
            let log = std::fs::read(&log_path)
                .map(|bytes| decode_text(&bytes))
                .unwrap_or_default();
            let stderr = String::from_utf8_lossy(&output.stderr);
            let details = if !log.trim().is_empty() {
                log
            } else {
                stderr.into_owned()
            };
            return Err(LtspiceError::Exec {
                code: output.status.code(),
                details,
            });
        }

        let bytes = std::fs::read(&raw_path).map_err(LtspiceError::Io)?;
        let text = decode_text(&bytes);
        parse_table(&text).map_err(LtspiceError::Parse)
    }
}

impl Backend for Ltspice {
    type Error = LtspiceError;

    fn run_op(
        &self,
        netlist: &str,
        supplies: &[DcSupply],
    ) -> Result<OperatingPoint, LtspiceError> {
        let deck = inject(netlist, supplies);
        Ok(operating_point(self.run_raw(&deck, ".op")?)
            .map_err(LtspiceError::Parse)?
            .with_supplies(injected(supplies)))
    }

    fn run_tran(
        &self,
        netlist: &str,
        sources: &[TranSource],
        params: Tran,
    ) -> Result<Transient, LtspiceError> {
        let deck = inject_tran(netlist, sources, params.step_seconds());
        let inputs = sources
            .iter()
            .filter(|source| source.is_time_varying())
            .map(|source| crate::node_key(source.node()))
            .collect();
        Ok(transient(self.run_raw(&deck, &tran_directive(&params))?)
            .map_err(LtspiceError::Parse)?
            .with_inputs(inputs))
    }

    fn run_ac(
        &self,
        netlist: &str,
        supplies: &[AcSupply],
        params: Ac,
    ) -> Result<Spectra, LtspiceError> {
        let deck = inject(netlist, supplies);
        spectra(self.run_raw(&deck, &ac_directive(&params))?)
            .map_err(LtspiceError::Parse)
    }
}

fn spawn_error(program: &str, source: std::io::Error) -> LtspiceError {
    let program = program.to_owned();
    if source.kind() == std::io::ErrorKind::NotFound {
        LtspiceError::NotInstalled { program, source }
    } else {
        LtspiceError::Spawn { program, source }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LtspiceError {
    #[error(
        "{program} was not found on PATH; install ltspice or pass an explicit binary"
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

    #[error("io error while running ltspice")]
    Io(#[source] std::io::Error),

    #[error("ltspice failed ({}):\n{details}", exit_reason(*code))]
    Exec { code: Option<i32>, details: String },

    #[error("could not parse ltspice rawfile: {0}")]
    Parse(String),
}

fn build_deck(netlist: &str, directive: &str) -> String {
    let rewritten = rewrite_includes_for_wine(netlist);
    format!("{rewritten}\n.options plotwinsize=0\n{directive}\n.end\n")
}

/// On Unix (where LTspice runs under Wine), translate POSIX absolute paths
/// inside `.include` and `.lib` directives into Wine `Z:\...` paths so LTspice
/// can open model files cleanly.
fn rewrite_includes_for_wine(netlist: &str) -> String {
    if !cfg!(unix) {
        return netlist.to_owned();
    }
    netlist
        .lines()
        .map(rewrite_include_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn rewrite_include_line(line: &str) -> String {
    let trimmed = line.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    let directive = if lower.starts_with(".include") {
        ".include"
    } else if lower.starts_with(".lib") {
        ".lib"
    } else {
        return line.to_owned();
    };
    let rest = trimmed[directive.len()..].trim();
    let (quoted, path) = if let Some(inner) =
        rest.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
    {
        (true, inner)
    } else {
        (false, rest)
    };
    if !path.starts_with('/') {
        return line.to_owned();
    }
    let wine_path = format!("Z:{}", path.replace('/', "\\"));
    if quoted {
        format!("{directive} \"{wine_path}\"")
    } else {
        format!("{directive} {wine_path}")
    }
}

fn tran_directive(params: &Tran) -> String {
    // LTspice syntax: .tran <Tprint> <Tstop> [<Tstart> [<dTmax>]]
    format!(
        ".tran 0 {} {} {}",
        params.stop_seconds(),
        params.start_seconds(),
        params.step_seconds()
    )
}

fn ac_directive(params: &Ac) -> String {
    format!(
        ".ac {} {} {} {}",
        params.sweep.keyword(),
        params.points,
        params.fstart,
        params.fstop,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sweep;

    #[test]
    fn tran_directive_uses_ltspice_argument_order() {
        let tran = Tran::new(10e-6, 5e-3).start(1e-3);
        assert_eq!(tran_directive(&tran), ".tran 0 0.005 0.001 0.00001");
    }

    #[test]
    fn ac_directive_renders_with_leading_dot() {
        let ac = Ac {
            sweep: Sweep::Dec,
            points: 20,
            fstart: 10.0,
            fstop: 100e3,
        };
        assert_eq!(ac_directive(&ac), ".ac dec 20 10 100000");
    }

    #[test]
    fn rewrites_posix_include_paths_for_wine() {
        assert_eq!(
            rewrite_include_line(".include \"/home/user/lib/foo.lib\""),
            ".include \"Z:\\home\\user\\lib\\foo.lib\""
        );
        assert_eq!(
            rewrite_include_line(".lib /tmp/models.lib"),
            ".lib Z:\\tmp\\models.lib"
        );
        assert_eq!(
            rewrite_include_line(".include \"relative/foo.lib\""),
            ".include \"relative/foo.lib\""
        );
    }

    #[test]
    fn parses_ltspice_uppercase_voltage_variables() {
        let raw = "\
Title: Z:\\tmp\\op.cir
Plotname: Operating Point
Flags: real
No. Variables: 2
No. Points:            1
Variables:
\t0\tV(IN)\tvoltage
\t1\tV(/VBUS)\tvoltage
Values:
0\t\t1.680000000000000e+01
\t1.679000000000000e+01
";
        let op = operating_point(parse_table(raw).expect("parses"))
            .expect("op point");
        assert!((op.node("in").unwrap().volts() - 16.8).abs() < 1e-12);
        assert!((op.node("/VBUS").unwrap().volts() - 16.79).abs() < 1e-12);
    }

    #[test]
    fn absent_ltspice_points_at_path() {
        let lt = Ltspice::with_binary("definitely-not-an-ltspice-binary");
        let err = lt.run_op("* empty\nR1 a 0 1k", &[]).unwrap_err();
        assert!(matches!(err, LtspiceError::NotInstalled { .. }), "{err}");
    }
}
