//! The user's own rules from the policy.

use super::Context;
use crate::models::Finding;
use crate::re::{first, is_match};

pub fn custom_rules(ctx: &Context) -> Vec<Finding> {
    let text = ctx.call.text();
    let mut out = vec![];
    for rule in &ctx.policy.custom_rules {
        if rule.tools.as_ref().is_some_and(|t| !is_match(t, &ctx.call.tool)) {
            continue;
        }
        if let Some(found) = first(&rule.pattern, &text) {
            let mut finding = Finding::new(&rule.id, rule.severity, rule.message.clone(), &[], &[], found);
            finding.owasp = rule.owasp.clone();
            out.push(finding);
        }
    }
    out
}
