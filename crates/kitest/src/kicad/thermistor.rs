//! NTC thermistors, whose temperature a test sets.

use std::borrow::Cow;
use std::collections::BTreeMap;

use super::element::{Element, element_name, node, reference_prefix};
use super::netlist::NetlistError;
use super::value::{self, Unit};
use super::{Component, LibraryPart};

/// Reference prefix of the parts kitest treats as thermistors.
const PREFIX: &str = "TH";
/// The field holding a thermistor's B constant, in kelvin.
pub(crate) const B_FIELD: &str = "B";
/// Temperature at which a thermistor's Value is its resistance, in °C.
const REFERENCE_CELSIUS: f64 = 25.0;
/// Absolute zero, in °C.
const ABSOLUTE_ZERO_CELSIUS: f64 = -273.15;

/// The temperature a test gives each thermistor, by reference, in °C.
pub type Temperatures = BTreeMap<String, f64>;

/// True if `component` has a thermistor's reference.
pub(crate) fn is_thermistor(component: &Component) -> bool {
    reference_prefix(component).eq_ignore_ascii_case(PREFIX)
}

/// `component` as a resistor at `celsius`, or at 25 °C without one, from
/// its Value at 25 °C and the B constant in `b_text`.
pub(crate) fn element<'a>(
    component: &Component,
    part: &LibraryPart,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
    b_text: &str,
    celsius: Option<f64>,
) -> Result<Element<'a>, NetlistError> {
    let reference = &component.reference;
    let problem = |reason: String| NetlistError::Thermistor {
        reference: reference.clone(),
        reason,
    };
    let [first, second] = part.pins.as_slice() else {
        return Err(problem(format!(
            "its symbol has {} pins rather than 2",
            part.pins.len()
        )));
    };
    let r25 = value::parse(&component.value, Unit::Ohm).ok_or_else(|| {
        problem(format!(
            "its Value {:?} is not a resistance at 25 °C",
            component.value
        ))
    })?;
    let b = b_constant(b_text).ok_or_else(|| {
        problem(format!(
            "its {B_FIELD} field {b_text:?} is not a B constant in kelvin, \
             such as 3380"
        ))
    })?;
    let celsius = celsius.unwrap_or(REFERENCE_CELSIUS);
    if !celsius.is_finite() || celsius <= ABSOLUTE_ZERO_CELSIUS {
        return Err(problem(format!(
            "{celsius} °C is not above absolute zero"
        )));
    }
    let ohms = resistance(r25, b, celsius);
    Ok(Element {
        line: format!(
            "{} {} {} {ohms:e}",
            element_name('R', reference),
            node(component, &first.number, nodes)?,
            node(component, &second.number, nodes)?,
        ),
        card: None,
        defaulted: false,
        transistor: None,
    })
}

/// The B constant `text` gives in kelvin, with or without a `K` unit.
fn b_constant(text: &str) -> Option<f64> {
    let number = text.trim().trim_end_matches(['K', 'k']).trim();
    number
        .parse::<f64>()
        .ok()
        .filter(|b| b.is_finite() && *b > 0.0)
}

/// The resistance at `celsius` of a thermistor that is `r25` ohms at 25 °C,
/// with B constant `b` in kelvin.
fn resistance(r25: f64, b: f64, celsius: f64) -> f64 {
    let kelvin = |celsius: f64| celsius - ABSOLUTE_ZERO_CELSIUS;
    r25 * (b * (1.0 / kelvin(celsius) - 1.0 / kelvin(REFERENCE_CELSIUS))).exp()
}

#[cfg(test)]
mod tests {
    use super::super::{LibraryId, LibraryPin, PinKind};
    use super::*;

    /// TH1 of Value `value` between nets `a` and `b`, with `pins` pins.
    fn thermistor(value: &str, pins: usize) -> (Component, LibraryPart) {
        let numbers: Vec<String> = (1..=pins).map(|n| n.to_string()).collect();
        let component = Component {
            reference: "TH1".into(),
            value: value.into(),
            library: LibraryId {
                library: "lib".into(),
                part: "Thermistor_NTC".into(),
            },
            fields: BTreeMap::new(),
            pins: numbers
                .iter()
                .zip(["a", "b", "c"])
                .map(|(number, net)| (number.clone(), net.to_owned()))
                .collect(),
            sheet: "/".into(),
            excluded_from_sim: false,
            dnp: false,
        };
        let part = LibraryPart {
            fields: BTreeMap::new(),
            pins: numbers
                .into_iter()
                .map(|number| LibraryPin {
                    number,
                    name: String::new(),
                    kind: PinKind::Passive,
                })
                .collect(),
        };
        (component, part)
    }

    fn line(
        value: &str,
        b: &str,
        celsius: Option<f64>,
    ) -> Result<String, NetlistError> {
        let (component, part) = thermistor(value, 2);
        let nodes = ["a", "b"]
            .into_iter()
            .map(|net| (net, Cow::Borrowed(net)))
            .collect();
        element(&component, &part, &nodes, b, celsius)
            .map(|element| element.line)
    }

    /// The ohms written on an element line.
    fn ohms(line: &str) -> f64 {
        line.rsplit(' ').next().unwrap().parse().unwrap()
    }

    #[test]
    fn an_unset_thermistor_is_its_value() {
        assert_eq!(line("10k", "3380", None).unwrap(), "RTH1 a b 1e4");
    }

    #[test]
    fn heat_lowers_an_ntc_by_its_b_constant() {
        // Murata NCP18XH103F03RB: 10k, B25/50 3380 K.
        let at_50 = ohms(&line("10k", "3380K", Some(50.0)).unwrap());
        let expected = 1e4 * (3380.0 * (1.0 / 323.15 - 1.0 / 298.15_f64)).exp();
        assert!((at_50 - expected).abs() < 1e-6, "{at_50} != {expected}");
        assert!((4100.0..4200.0).contains(&at_50), "{at_50}");
        let at_0 = ohms(&line("10k", "3380", Some(0.0)).unwrap());
        assert!(at_0 > 1e4, "{at_0}");
    }

    #[test]
    fn a_bad_value_b_constant_or_temperature_names_the_part() {
        for (value, b, celsius) in [
            ("NTC", "3380", None),
            ("10k", "hot", None),
            ("10k", "-3380", None),
            ("10k", "3380", Some(-300.0)),
            ("10k", "3380", Some(f64::NAN)),
        ] {
            let error = line(value, b, celsius).unwrap_err();
            assert!(
                matches!(&error, NetlistError::Thermistor { reference, .. } if reference == "TH1"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_thermistor_needs_two_pins() {
        let (component, part) = thermistor("10k", 3);
        let nodes = ["a", "b", "c"]
            .into_iter()
            .map(|net| (net, Cow::Borrowed(net)))
            .collect();
        assert!(element(&component, &part, &nodes, "3380", None).is_err());
    }
}
