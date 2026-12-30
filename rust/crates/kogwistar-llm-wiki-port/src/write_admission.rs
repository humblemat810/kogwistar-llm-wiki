//! Optional ACL admission gate for Rust-side graph writes.

use std::fmt;

/// Mirrors Python `security/write_admission.py::ensure_acl_write_allowed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclWriteDecision {
    pub visible: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclWriteDenial {
    pub item_id: String,
    pub reason: String,
}

impl fmt::Display for AclWriteDenial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "acl_write_denied:{}:{}",
            self.reason, self.item_id
        )
    }
}

/// Reject a proposed write when the core ACL engine denies admission.
pub fn ensure_acl_write_allowed(
    item_id: &str,
    decision: &AclWriteDecision,
) -> Result<(), AclWriteDenial> {
    if decision.visible {
        Ok(())
    } else {
        Err(AclWriteDenial {
            item_id: item_id.to_owned(),
            reason: decision.reason.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_a_visible_core_decision() {
        let decision = AclWriteDecision {
            visible: true,
            reason: "public".to_owned(),
        };
        assert!(ensure_acl_write_allowed("node:1", &decision).is_ok());
    }

    #[test]
    fn fails_closed_and_preserves_the_core_reason() {
        let decision = AclWriteDecision {
            visible: false,
            reason: "private".to_owned(),
        };
        let denial = ensure_acl_write_allowed("node:1", &decision).unwrap_err();
        assert_eq!(denial.item_id, "node:1");
        assert_eq!(denial.reason, "private");
        assert_eq!(denial.to_string(), "acl_write_denied:private:node:1");
    }
}
