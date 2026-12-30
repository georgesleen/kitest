//! Shared SPICE3 rawfile parser used by ngspice and LTspice backends.

use std::collections::BTreeMap;
use std::str::FromStr;

use num_complex::Complex64;

use crate::{OperatingPoint, Spectra, Transient};

const PLOTNAME_OP: &str = "Operating Point";
const PLOTNAME_TRAN: &str = "Transient Analysis";
const PLOTNAME_AC: &str = "AC Analysis";

/// The line before the values of a binary raw file.
const BINARY_MARKER: &[u8] = b"\nBinary:\n";

const AXIS_TIME: &str = "time";
const AXIS_FREQUENCY: &str = "frequency";

/// A parsed raw file, before it is interpreted as a particular analysis domain.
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

/// What a raw file says about its values before it lists them.
struct Header {
    plotname: String,
    n_points: usize,
    complex: bool,
    names: Vec<String>,
}

/// Parse the header of a raw file, and leave `lines` after its last variable.
fn parse_header(lines: &mut std::str::Lines) -> Result<Header, String> {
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

    let names = lines
        .by_ref()
        .take(n_vars)
        .map(|line| {
            line.split_whitespace()
                .nth(1)
                .map(str::to_owned)
                .ok_or_else(|| format!("malformed variable line: {line:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if names.len() != n_vars {
        return Err(format!(
            "expected {n_vars} variables, found {}",
            names.len()
        ));
    }

    Ok(Header {
        plotname,
        n_points,
        complex,
        names,
    })
}

/// Parse an ASCII SPICE3 raw file into a neutral [`RawTable`].
pub(super) fn parse_table(raw: &str) -> Result<RawTable, String> {
    let mut lines = raw.lines();
    let header = parse_header(&mut lines)?;
    lines
        .find(|line| line.starts_with("Values:"))
        .ok_or_else(|| "missing Values section".to_owned())?;

    let count = header.names.len() * header.n_points;
    let columns = if header.complex {
        let values = collect_values(lines, count, parse_complex)?;
        Columns::Complex(reshape(header.names, &values, header.n_points))
    } else {
        let values = collect_values(lines, count, |s| parse_num(s, "value"))?;
        Columns::Real(reshape(header.names, &values, header.n_points))
    };

    Ok(RawTable {
        plotname: header.plotname,
        n_points: header.n_points,
        columns,
    })
}

/// Parse a binary raw file from ngspice into a neutral [`RawTable`].
///
/// Each value is a native-endian `f64`, or two of them in a complex file.
pub(super) fn parse_binary_table(raw: &[u8]) -> Result<RawTable, String> {
    let marker = raw
        .windows(BINARY_MARKER.len())
        .position(|window| window == BINARY_MARKER)
        .ok_or_else(|| "missing Binary section".to_owned())?;
    let text = String::from_utf8_lossy(&raw[..marker]);
    let header = parse_header(&mut text.lines())?;
    let (numbers, rest) =
        raw[marker + BINARY_MARKER.len()..].as_chunks::<{ size_of::<f64>() }>();

    let per_value = if header.complex { 2 } else { 1 };
    let expected = header.names.len() * header.n_points * per_value;
    if numbers.len() != expected || !rest.is_empty() {
        return Err(format!(
            "expected {expected} binary numbers, found {} and {} more bytes",
            numbers.len(),
            rest.len()
        ));
    }

    let numbers: Vec<f64> =
        numbers.iter().copied().map(f64::from_ne_bytes).collect();
    let columns = if header.complex {
        let values: Vec<Complex64> = numbers
            .chunks_exact(per_value)
            .map(|pair| Complex64::new(pair[0], pair[1]))
            .collect();
        Columns::Complex(reshape(header.names, &values, header.n_points))
    } else {
        Columns::Real(reshape(header.names, &numbers, header.n_points))
    };

    Ok(RawTable {
        plotname: header.plotname,
        n_points: header.n_points,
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
    n_points: usize,
) -> BTreeMap<String, Vec<T>> {
    let n_vars = names.len();
    let mut signals = BTreeMap::new();
    for (v, name) in names.into_iter().enumerate() {
        let signal = (0..n_points).map(|p| values[p * n_vars + v]).collect();
        signals.insert(name, signal);
    }
    signals
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binary(flags: &str, points: usize, numbers: &[f64]) -> Vec<u8> {
        let header = format!(
            "Title: * t\nPlotname: Transient Analysis\nFlags: {flags}\n\
             No. Variables: 2\nNo. Points: {points}\nVariables:\n\
             \t0\ttime\ttime\n\t1\tv(out)\tvoltage\nBinary:\n"
        );
        let mut raw = header.into_bytes();
        raw.extend(numbers.iter().flat_map(|number| number.to_ne_bytes()));
        raw
    }

    #[test]
    fn a_binary_file_gives_each_variable_its_own_column() {
        let raw = binary("real", 2, &[0.0, 1.5, 1e-9, -2.5]);
        let Columns::Real(columns) = parse_binary_table(&raw).unwrap().columns
        else {
            panic!("expected real columns");
        };
        assert_eq!(columns["time"], [0.0, 1e-9]);
        assert_eq!(columns["v(out)"], [1.5, -2.5]);
    }

    #[test]
    fn a_complex_binary_file_has_two_numbers_for_each_value() {
        let raw = binary("complex", 1, &[10.0, 0.0, 0.5, -0.25]);
        let Columns::Complex(columns) =
            parse_binary_table(&raw).unwrap().columns
        else {
            panic!("expected complex columns");
        };
        assert_eq!(columns["v(out)"], [Complex64::new(0.5, -0.25)]);
    }

    #[test]
    fn a_cut_binary_file_is_an_error() {
        let mut raw = binary("real", 2, &[0.0, 1.5, 1e-9, -2.5]);
        raw.truncate(raw.len() - 3);
        let err = parse_binary_table(&raw).unwrap_err();
        assert!(err.contains("expected 4 binary numbers, found 3"), "{err}");
    }
}
