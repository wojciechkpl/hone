//! `Debug` helpers that keep secrets out of logs (`docs/plans/debug-redact-spec.md`).

use std::collections::HashMap;
use std::fmt;

/// Prints as `<redacted>`.
pub struct Redacted;

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// An optional secret: `Some(<redacted>)` or `None`, on one line even under `{:#?}`.
pub struct RedactedOpt<'a>(pub &'a Option<String>);

impl fmt::Debug for RedactedOpt<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Some(<redacted>)"
        } else {
            "None"
        })
    }
}

/// A map whose keys print and whose values are hidden.
pub struct RedactedValues<'a>(pub &'a HashMap<String, String>);

impl fmt::Debug for RedactedValues<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.keys().map(|k| (k, Redacted)))
            .finish()
    }
}
