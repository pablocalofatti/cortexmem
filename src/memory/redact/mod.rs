//! Secret handling in two tiers.
//!
//! * Tier 1 ([`Redactor`]): a small set of fixed-prefix and structural credential formats plus
//!   the user's `[redaction] extra_patterns`. Applied at save time and by `scrub`; destructive,
//!   so it must stay close to zero false positives.
//! * Tier 2 ([`crate::memory::detect::Detector`]): generic heuristics that only flag text at
//!   the export, git-sync and cloud gates.

pub(crate) mod engine;
pub(crate) mod heuristics;
pub(crate) mod tier1;
pub(crate) mod values;

use crate::config::RedactionConfig;
pub use engine::{Redaction, RedactionFinding, SecretKind};
use engine::{Rule, Tier, always, redact_with};

pub struct Redactor {
    enabled: bool,
    extra: Vec<Rule>,
}

impl Default for Redactor {
    fn default() -> Self {
        Self::from_config(&RedactionConfig::default())
    }
}

impl Redactor {
    pub fn from_config(config: &RedactionConfig) -> Self {
        let extra = config
            .extra_patterns
            .iter()
            .filter_map(|p| Rule::compile(SecretKind::Custom, p, always, Tier::Hard))
            .collect();
        Self {
            enabled: config.enabled,
            extra,
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            extra: Vec::new(),
        }
    }

    pub(crate) fn user_rules(&self) -> &[Rule] {
        &self.extra
    }

    /// Tier-1 redaction for text about to be stored; a no-op when `[redaction] enabled = false`.
    pub fn redact(&self, input: &str) -> Redaction {
        if !self.enabled {
            return Redaction::unchanged(input);
        }
        self.redact_always(input)
    }

    /// Tier-1 redaction even when save-time redaction is disabled, for `scrub`.
    pub fn redact_always(&self, input: &str) -> Redaction {
        redact_with(input, tier1::RULES.iter().chain(self.extra.iter()))
    }

    pub fn redact_list(&self, items: &[String]) -> (Vec<String>, usize) {
        let mut count = 0;
        let redacted = items
            .iter()
            .map(|item| {
                let r = self.redact(item);
                count += r.count;
                r.text
            })
            .collect();
        (redacted, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redact(input: &str) -> Redaction {
        Redactor::default().redact(input)
    }

    #[test]
    fn should_keep_key_and_redact_only_the_token() {
        let r = redact(concat!(
            "GITHUB_TOKEN=ghp_",
            "FAKEfakeFAKEfakeFAKEfakeFAKEfake1234"
        ));

        assert_eq!(r.count, 1);
        assert_eq!(r.text, "GITHUB_TOKEN=[REDACTED:github_token]");
        assert!(r.findings[0].hard);
    }

    #[test]
    fn should_leave_generic_assignments_for_the_gate() {
        for input in [
            "password=hunter2",
            "LLC_DB_PASS=FakePassw0rd",
            "sshpass -p 'Fake Pass 1' ssh host",
            "**Password:** hunter22x",
        ] {
            assert_eq!(redact(input).text, input);
        }
    }

    #[test]
    fn should_leave_connection_string_passwords_for_the_gate() {
        for input in ["postgres://u:p@h/db", "postgres://u:Fake@Pass@h/db"] {
            assert_eq!(redact(input).text, input);
        }
    }

    #[test]
    fn should_report_masked_context_for_each_finding() {
        let r = redact(concat!(
            "first AKIA",
            "FAKEFAKEFAKE2345 then glpat-",
            "FAKEfakeFAKEfake1234 end"
        ));

        assert_eq!(r.count, 2);
        for finding in &r.findings {
            assert!(
                !finding
                    .context
                    .contains(concat!("AKIA", "FAKEFAKEFAKE2345"))
            );
            assert!(!finding.context.contains("FAKEfakeFAKEfake1234"));
            assert!(
                !finding
                    .masked_original
                    .contains(concat!("AKIA", "FAKEFAKEFAKE2345"))
            );
            assert!(!finding.masked_original.contains("FAKEfakeFAKEfake1234"));
        }
        assert!(
            r.findings[1]
                .masked_original
                .contains("then gl************ end")
        );
    }

    #[test]
    fn should_be_idempotent_on_already_redacted_text() {
        let once = redact(concat!(
            "AKIA",
            "FAKEFAKEFAKE2345 glpat-",
            "FAKEfakeFAKEfake1234"
        ));

        let twice = redact(&once.text);

        assert_eq!(twice.count, 0);
        assert_eq!(twice.text, once.text);
    }

    #[test]
    fn should_count_every_secret_in_text() {
        let r = redact(concat!(
            "a AKIA",
            "FAKEFAKEFAKE2345 b glpat-",
            "FAKEfakeFAKEfake1234 c sk-ant-",
            "FAKEfakeFAKEfake1234"
        ));

        assert_eq!(r.count, 3);
    }

    #[test]
    fn should_return_input_unchanged_when_disabled_but_redact_always_for_scrub() {
        let redactor = Redactor::from_config(&RedactionConfig {
            enabled: false,
            extra_patterns: vec!["FAKEINTERNAL-[0-9]{6}".into()],
        });

        assert_eq!(redactor.redact("FAKEINTERNAL-123456").count, 0);
        let scrubbed = redactor.redact_always("ticket FAKEINTERNAL-123456 here");
        assert_eq!(scrubbed.text, "ticket [REDACTED:custom] here");
        assert!(scrubbed.findings[0].hard);
    }

    #[test]
    fn should_apply_extra_patterns_and_skip_invalid_ones() {
        let config = RedactionConfig {
            enabled: true,
            extra_patterns: vec![r"INTERNAL-[0-9]{6}".into(), "(".into()],
        };

        let r = Redactor::from_config(&config).redact("ticket INTERNAL-123456 done");

        assert_eq!(r.text, "ticket [REDACTED:custom] done");
    }
}
