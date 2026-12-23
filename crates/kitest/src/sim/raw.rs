//! Shared SPICE3 ASCII rawfile parser used by ngspice and LTspice backends.

use std::collections::BTreeMap;
use std::str::FromStr;

use num_complex::Complex64;

use crate::{OperatingPoint, Spectra, Transient};

const PLOTNAME_OP: &str = "Operating Point";
const PLOTNAME_TRAN: &str = "Transient Analysis";
const PLOTNAME_AC: &str = "AC Analysis";

const AXIS_TIME: &str = "time";
const AXIS_FREQUENCY: &str = "frequency";

/// A parsed ASCII raw file, before it is interpreted as a particular analysis domain.
#[derive(Debug)]
pub(super) struct RawTable {
    pub(super) plotname: String,
    pub(super) n_points: usize,
    pub(super) columns: Columns,
}

#[derive(Debug)]
pub(super) enum Columns {
    Real(BTreeMap<String, Vec<f64>>),
    Complex(BTreeMap<String, Vec<Complex64>>),
}

/// Decode raw file bytes as UTF-8 or UTF-16LE (with or without BOM).
pub(super) fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16_le(&bytes[2..]);
    }
    let sample = &bytes[..bytes.len().min(64)];
    if sample.contains(&0) && bytes.len() >= 2 && bytes.len().is_multiple_of(2)
    {
        return decode_utf16_le(bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_utf16_le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Parse an ASCII SPICE3 raw file into a neutral [`RawTable`].
pub(super) fn parse_table(raw: &str) -> Result<RawTable, String> {
    let mut lines = raw.lines();
    let mut plotname = None;
    let mut n_vars: Option<usize> = None;
    let mut n_points: Option<usize> = None;
    let mut complex = false;

    for line in lines.by_ref() {
        if line.starts_with("Variables:") {
            break;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "Plotname" => plotname = Some(value.trim().to_owned()),
            "No. Variables" => n_vars = Some(parse_num(value, "count")?),
            "No. Points" => n_points = Some(parse_num(value, "count")?),
            "Flags" => complex = value.contains("complex"),
            _ => {}
        }
    }

    let plotname = plotname.ok_or_else(|| "missing Plotname".to_owned())?;
    let n_vars = n_vars.ok_or_else(|| "missing No. Variables".to_owned())?;
    let n_points = n_points.ok_or_else(|| "missing No. Points".to_owned())?;

    let mut names = Vec::with_capacity(n_vars);
    for line in lines.by_ref().take(n_vars) {
        let name = line
            .split_whitespace()
            .nth(1)
            .ok_or_else(|| format!("malformed variable line: {line:?}"))?;
        names.push(name.to_owned());
    }

    lines
        .find(|line| line.starts_with("Values:"))
        .ok_or_else(|| "missing Values section".to_owned())?;

    let count = n_vars * n_points;
    let columns = if complex {
        let values = collect_values(lines, count, parse_complex)?;
        Columns::Complex(reshape(names, &values, n_vars, n_points))
    } else {
        let values = collect_values(lines, count, |s| parse_num(s, "value"))?;
        Columns::Real(reshape(names, &values, n_vars, n_points))
    };

    Ok(RawTable {
        plotname,
        n_points,
        columns,
    })
}

/// Interpret a raw file as an operating point: one real value per node.
pub(super) fn operating_point(
    table: RawTable,
) -> Result<OperatingPoint, String> {
    expect_plotname(&table, PLOTNAME_OP)?;
    let columns = real_columns(table.columns, "operating point")?;
    if table.n_points != 1 {
        return Err(format!(
            "operating point has {} points, expected 1",
            table.n_points
        ));
    }
    let voltages = columns
        .iter()
        .filter_map(|(var, series)| Some((node_name(var)?, series[0])))
        .collect();
    let branches = columns
        .iter()
        .filter_map(|(var, series)| Some((branch_name(var)?, series[0])))
        .collect();
    Ok(OperatingPoint::new(voltages, branches))
}

/// The voltage of each node at the last point of a raw file.
pub(super) fn last_voltages(
    table: RawTable,
) -> Result<Vec<(String, f64)>, String> {
    let columns = real_columns(table.columns, "transient")?;
    Ok(columns
        .iter()
        .filter_map(|(var, series)| Some((node_name(var)?, *series.last()?)))
        .collect())
}

/// Interpret a raw file as a transient run: a `time` axis plus node series.
pub(super) fn transient(table: RawTable) -> Result<Transient, String> {
    expect_plotname(&table, PLOTNAME_TRAN)?;
    let mut columns = real_columns(table.columns, "transient")?;
    let time = columns
        .remove(AXIS_TIME)
        .ok_or_else(|| "transient result missing time axis".to_owned())?;
    Ok(Transient::new(time, node_signals(columns)))
}

/// Interpret a raw file as an AC sweep: a `frequency` axis plus complex node series.
pub(super) fn spectra(table: RawTable) -> Result<Spectra, String> {
    expect_plotname(&table, PLOTNAME_AC)?;
    let Columns::Complex(mut columns) = table.columns else {
        return Err("AC result is not complex-valued".to_owned());
    };
    let frequency = columns
        .remove(AXIS_FREQUENCY)
        .ok_or_else(|| "AC result missing frequency axis".to_owned())?
        .into_iter()
        .map(|c| c.re)
        .collect();
    Ok(Spectra::new(frequency, node_signals(columns)))
}

fn expect_plotname(table: &RawTable, expected: &str) -> Result<(), String> {
    if table.plotname == expected {
        Ok(())
    } else {
        Err(format!(
            "expected plotname {expected:?}, got {:?}",
            table.plotname
        ))
    }
}

fn real_columns(
    columns: Columns,
    what: &str,
) -> Result<BTreeMap<String, Vec<f64>>, String> {
    match columns {
        Columns::Real(m) => Ok(m),
        Columns::Complex(_) => Err(format!("{what} result is not real-valued")),
    }
}

/// Re-key voltage columns (`v(node)` / `V(node)`) by lowercased bare node name,
/// dropping non-voltage vars.
fn node_signals<T>(
    columns: BTreeMap<String, Vec<T>>,
) -> BTreeMap<String, Vec<T>> {
    columns
        .into_iter()
        .filter_map(|(var, series)| Some((node_name(&var)?, series)))
        .collect()
}

/// The lowercased node inside a voltage variable: `V(OUT)` -> `out`; `None` for other vars.
fn node_name(var: &str) -> Option<String> {
    let lower = var.to_ascii_lowercase();
    Some(lower.strip_prefix("v(")?.strip_suffix(')')?.to_owned())
}

/// The lowercased element inside a branch current variable: `I(V1)` -> `v1`;
/// `None` for other vars.
fn branch_name(var: &str) -> Option<String> {
    let lower = var.to_ascii_lowercase();
    Some(lower.strip_prefix("i(")?.strip_suffix(')')?.to_owned())
}

fn parse_num<T: FromStr>(s: &str, what: &str) -> Result<T, String> {
    s.trim().parse().map_err(|_| format!("bad {what}: {s:?}"))
}

fn parse_complex(s: &str) -> Result<Complex64, String> {
    let (re, im) = s
        .split_once(',')
        .ok_or_else(|| format!("bad complex: {s:?}"))?;
    Ok(Complex64::new(
        parse_num(re, "value")?,
        parse_num(im, "value")?,
    ))
}

fn collect_values<T>(
    lines: std::str::Lines,
    expected: usize,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    let mut values: Vec<T> = vec![];
    for line in lines {
        let Some(token) = line.split_whitespace().last() else {
            continue;
        };
        values.push(parse(token)?);
    }
    if values.len() != expected {
        return Err(format!(
            "expected {expected} values, found {}",
            values.len()
        ));
    }
    Ok(values)
}

fn reshape<T: Copy>(
    names: Vec<String>,
    values: &[T],
    n_vars: usize,
    n_points: usize,
) -> BTreeMap<String, Vec<T>> {
    let mut signals = BTreeMap::new();
    for (v, name) in names.into_iter().enumerate() {
        let signal = (0..n_points).map(|p| values[p * n_vars + v]).collect();
        signals.insert(name, signal);
    }
    signals
}
