//! The label that ties an element in a netlist to its schematic part.

use std::fmt;

/// Start of the comment line that labels a part's elements.
const COMMENT: &str = "* part: ";
/// Separator between the fields of a label.
const SEPARATOR: &str = " | ";
/// Comment line that ends the last part's elements.
pub(crate) const END_OF_PARTS: &str = "* end of parts";

/// A schematic part as an error message names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartLabel {
    pub reference: String,
    pub value: String,
    /// The part's sheet, as KiCad writes its path of sheet names.
    pub sheet: String,
}

impl PartLabel {
    /// The netlist comment that labels the element lines after it.
    pub(crate) fn comment(&self) -> String {
        let fields = [&self.reference, &self.sheet, &self.value]
            .map(|field| one_line(field));
        format!("{COMMENT}{}", fields.join(SEPARATOR))
    }

    /// The label on a netlist `line`, if it is a label comment.
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let mut fields = line.strip_prefix(COMMENT)?.splitn(3, SEPARATOR);
        Some(Self {
            reference: fields.next()?.to_owned(),
            sheet: fields.next()?.to_owned(),
            value: fields.next()?.to_owned(),
        })
    }
}

impl fmt::Display for PartLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}", self.reference, self.value)?;
        match self.sheet.trim_matches('/') {
            "" => write!(f, ")"),
            sheet => write!(f, ", sheet {sheet})"),
        }
    }
}

/// `text` with each run of whitespace as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(value: &str, sheet: &str) -> PartLabel {
        PartLabel {
            reference: "U3".into(),
            value: value.into(),
            sheet: sheet.into(),
        }
    }

    #[test]
    fn a_label_reads_back_from_its_comment() {
        let label = label("LM358 | dual", "/Power Stage/Sense/");
        assert_eq!(PartLabel::parse(&label.comment()), Some(label));
    }

    #[test]
    fn a_label_stays_on_one_line() {
        assert_eq!(label("a\nb", "/").comment().lines().count(), 1);
    }

    #[test]
    fn other_comments_are_not_labels() {
        assert_eq!(PartLabel::parse("* kitest netlist"), None);
        assert_eq!(PartLabel::parse(END_OF_PARTS), None);
    }

    #[test]
    fn a_sheet_below_the_top_is_named() {
        assert_eq!(label("LM358", "/").to_string(), "U3 (LM358)");
        assert_eq!(
            label("LM358", "/MCU/IO/").to_string(),
            "U3 (LM358, sheet MCU/IO)"
        );
    }
}
