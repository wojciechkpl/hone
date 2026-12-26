//! `Debug` helpers that keep secrets out of logs (`docs/plans/debug-redact-spec.md`).

use std::fmt;

/// An optional secret: `Some(<redacted>)` or `None`, on one line even under `{:#?}`.
pub(crate) struct RedactedOpt<'a>(pub(crate) &'a Option<String>);

impl fmt::Debug for RedactedOpt<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Some(<redacted>)"
        } else {
            "None"
        })
    }
}
