//! Pins that a test moves from their net to another node.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use super::Component;
use super::netlist::NetlistError;

/// One pin of a placed part, written as `R34.1`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pin {
    pub reference: String,
    pub number: String,
}

/// A text that does not name a [`Pin`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not a pin; write a reference and a pin number, such as \"R34.1\""
)]
pub struct PinError(String);

impl FromStr for Pin {
    type Err = PinError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.trim().split_once('.') {
            Some((reference, number))
                if !reference.is_empty() && !number.is_empty() =>
            {
                Ok(Self {
                    reference: reference.to_owned(),
                    number: number.to_owned(),
                })
            }
            _ => Err(PinError(text.to_owned())),
        }
    }
}

impl fmt::Display for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.reference, self.number)
    }
}

/// The net or new node that a test moves each pin to.
pub type Connections = BTreeMap<Pin, String>;

/// The pins of `component` in `connections`, each with where it goes.
pub(super) fn moves<'c>(
    component: &Component,
    connections: &'c Connections,
) -> Vec<(&'c Pin, &'c String)> {
    connections
        .iter()
        .filter(|(pin, _)| pin.reference == component.reference)
        .collect()
}

/// `component` with each of `moves` made.
pub(super) fn moved<'c>(
    component: &'c Component,
    moves: &[(&Pin, &String)],
) -> Result<Cow<'c, Component>, NetlistError> {
    let mut placed = Cow::Borrowed(component);
    for (pin, node) in moves {
        if node.trim().is_empty() {
            return Err(NetlistError::UnnamedNode {
                pin: (*pin).clone(),
            });
        }
        match placed.to_mut().pins.get_mut(&pin.number) {
            Some(net) => net.clone_from(node),
            None => {
                return Err(NetlistError::NoSuchPin {
                    reference: component.reference.clone(),
                    pin: pin.number.clone(),
                    pins: component
                        .pins
                        .keys()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", "),
                });
            }
        }
    }
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_reads_and_prints_its_reference_and_number() {
        let pin: Pin = " U10.A4 ".parse().unwrap();
        assert_eq!(
            (pin.reference.as_str(), pin.number.as_str()),
            ("U10", "A4")
        );
        assert_eq!(pin.to_string(), "U10.A4");
    }

    #[test]
    fn a_text_without_a_reference_and_a_number_is_not_a_pin() {
        for text in ["", "R34", "R34.", ".1", "R34-1"] {
            assert!(text.parse::<Pin>().is_err(), "{text:?} parsed");
        }
    }
}
