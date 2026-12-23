//! Reading what ngspice prints when it cannot solve a circuit.

/// The start of the ngspice warning that names nodes with no DC solution.
const SINGULAR: &str = "singular matrix:  check node";
/// The start of the line on which ngspice gives up an analysis.
const ABORT: &str = "doAnalyses: ";
/// What ngspice writes before the place it blames.
const BLAME: &str = "trouble with ";
/// What ngspice writes before the time a transient stopped at.
const TIME: &str = "time = ";
/// What ngspice writes before an operator whose operands overflowed.
const OVERFLOW: &str = "out of range for ";
/// What ngspice writes before the element an overflow happened in.
const OVERFLOW_AT: &str = "in line ";
/// Heading of the table of node voltages at the last iteration.
const LAST_VOLTAGES: &str = "Last Node Voltages";
/// Mark on a voltage that was still changing at the last iteration.
const UNSETTLED: &str = "*";

/// An analysis that ngspice gave up because it did not converge.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Abort {
    /// Seconds into a transient, or `None` at the operating point.
    pub(super) time: Option<f64>,
    /// The node or element ngspice blames, by its own name for it.
    pub(super) blamed: Option<String>,
}

/// Each element whose arithmetic ngspice reports as overflowing, once.
pub(super) fn overflows(stderr: &str) -> Vec<String> {
    let mut elements: Vec<String> = Vec::new();
    let mut lines = stderr.lines().peekable();
    while let Some(line) = lines.next() {
        if !line.contains(OVERFLOW) {
            continue;
        }
        let Some((_, element)) =
            lines.peek().and_then(|next| next.split_once(OVERFLOW_AT))
        else {
            continue;
        };
        let element = element.trim();
        if !elements.iter().any(|known| known == element) {
            elements.push(element.to_owned());
        }
    }
    elements
}

/// The node voltages and branch currents at ngspice's last iteration.
#[derive(Debug, Default, PartialEq)]
pub(super) struct LastIteration {
    /// Whether any value was not a number.
    pub(super) not_a_number: bool,
    /// The names whose values were still changing.
    pub(super) unsettled: Vec<String>,
}

/// The last iteration that ngspice printed to `stdout`, if it printed one.
pub(super) fn last_iteration(stdout: &str) -> LastIteration {
    let mut last = LastIteration::default();
    for line in stdout
        .lines()
        .skip_while(|line| line.trim() != LAST_VOLTAGES)
    {
        let columns: Vec<&str> = line.split_whitespace().collect();
        let [name, value, previous, mark @ ..] = columns.as_slice() else {
            continue;
        };
        let (Ok(value), Ok(previous)) =
            (value.parse::<f64>(), previous.parse::<f64>())
        else {
            continue;
        };
        last.not_a_number |= value.is_nan() || previous.is_nan();
        if mark == [UNSETTLED] {
            last.unsettled.push((*name).to_owned());
        }
    }
    last
}

/// Each node ngspice names in a singular-matrix warning, once, in order.
pub(super) fn singular_nodes(stderr: &str) -> Vec<String> {
    let mut nodes: Vec<String> = Vec::new();
    for line in stderr.lines() {
        let Some((_, named)) = line.split_once(SINGULAR) else {
            continue;
        };
        let named = named.strip_prefix('s').unwrap_or(named);
        for node in named.trim().split(" and ") {
            if !nodes.iter().any(|known| known == node) {
                nodes.push(node.to_owned());
            }
        }
    }
    nodes
}

/// The analysis ngspice gave up for want of convergence, if it did.
pub(super) fn abort(stderr: &str) -> Option<Abort> {
    let reason = stderr.lines().find_map(|line| {
        let (_, reason) = line.split_once(ABORT)?;
        let lower = reason.to_lowercase();
        (lower.contains("timestep too small") || lower.contains("convergence"))
            .then_some(reason)
    })?;
    let time = reason
        .split_once(TIME)
        .and_then(|(_, rest)| rest.split(',').next())
        .and_then(|seconds| seconds.trim().parse().ok());
    let blamed = reason.split_once(BLAME).map(|(_, blamed)| {
        blamed
            .trim()
            .trim_start_matches("node ")
            // An element is written as `model-instance name`.
            .rsplit("-instance ")
            .next()
            .unwrap_or(blamed)
            .trim_matches('"')
            .to_owned()
    });
    Some(Abort { time, blamed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singular_matrix_warnings_name_each_node_once() {
        let stderr = "Warning: singular matrix:  check node /a\n\n\
                      Note: Starting dynamic gmin stepping\n\
                      Warning: singular matrix:  check node /a\n\
                      Warning: singular matrix:  check nodes b and /c\n";
        assert_eq!(singular_nodes(stderr), ["/a", "b", "/c"]);
        assert!(singular_nodes("Note: Starting source stepping\n").is_empty());
    }

    #[test]
    fn a_transient_abort_gives_its_time_and_the_node_blamed() {
        let stderr = "doAnalyses: TRAN:  Timestep too small; \
                      time = 0.0004, timestep = 1.25e-18: \
                      trouble with node \"xu3.x\"\n";
        assert_eq!(
            abort(stderr),
            Some(Abort {
                time: Some(0.0004),
                blamed: Some("xu3.x".into()),
            })
        );
    }

    #[test]
    fn an_operating_point_abort_gives_the_element_blamed() {
        let stderr = "doAnalyses: OP:  Timestep too small; trouble with \
                      xq7:fet_vdmos-instance m.xq7.m1\n";
        assert_eq!(
            abort(stderr),
            Some(Abort {
                time: None,
                blamed: Some("m.xq7.m1".into()),
            })
        );
    }

    #[test]
    fn an_overflow_names_the_element_it_happened_in() {
        let stderr = "Error: 9.9e+156, 2 out of range for ^\n    \
                      in line b.xu10.b_duty\n\
                      Error: 2.7e+202, 9.2e+203 out of range for *\n\
                      Warning: source stepping failed\n";
        assert_eq!(overflows(stderr), ["b.xu10.b_duty"]);
    }

    #[test]
    fn the_last_iteration_gives_the_values_still_changing() {
        let table = "Last Node Voltages\n\
            ------------------\n\n\
            Node                  Last Voltage        Previous Iter\n\
            ----                  ------------        -------------\n\
            /vlogic               0.987209         -4.24347e+10 *\n\
            /vin                  5                5\n";
        let last = last_iteration(table);
        assert_eq!(last.unsettled, ["/vlogic"]);
        assert!(!last.not_a_number);
        assert!(last_iteration(&table.replace('5', "-nan")).not_a_number);
    }

    #[test]
    fn another_failure_is_not_an_abort() {
        assert_eq!(abort("Error: unknown subckt: xu3 in 0 nothing\n"), None);
        assert_eq!(abort("doAnalyses: OP:  no such vector\n"), None);
    }
}
