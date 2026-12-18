//! Tier 1: credential formats recognized by a fixed vendor prefix or structure. These are
//! redacted at save time, so every rule here must be close to zero false positives. Shapes that
//! need judgement (connection-string passwords, `aws_secret_access_key = …`, `Bearer …`) live in
//! the tier-2 detector and only flag text at the gates.

use std::sync::LazyLock;

use super::engine::{Candidate, Rule, SecretKind, Tier, Validator, always};
use super::values::{
    has_digit, has_mixed_case, is_camel_case_name, is_camel_doc_placeholder, is_doc_placeholder,
    is_word_list_token,
};

pub(crate) static RULES: LazyLock<Vec<Rule>> = LazyLock::new(rules);

pub(crate) const PEM_HEADER: &str = r"-----BEGIN[A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----";
const PEM_FOOTER: &str = r"-----END[A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----";
pub(crate) const PEM_NEWLINE: &str = r"(?:\r?\n|(?:\\r)?\\n)";
pub(crate) const PEM_BASE64: &str = r"[A-Za-z0-9+/=]";
const PEM_ESCAPED_NEWLINE: &str = "\\n";
const PEM_MARKER_START: &str = "-----";
const PEM_HEADER_SEPARATOR: char = ':';
const AWS_DOCS_KEY_SUFFIX: &str = "EXAMPLE";
pub(crate) const AWS_ACCESS_KEY_PATTERN: &str = r"\b(?:AKIA|ASIA)[A-Z2-7]{16}\b";
const PREFIX_SEPARATOR: char = '_';
const TELEGRAM_ID_SEPARATOR: char = ':';

fn private_key_pattern() -> String {
    let encryption_headers = format!(r"(?:[ \t]*(?:Proc-Type|DEK-Info):[^\r\n\\]*{PEM_NEWLINE})*");
    let multi_line = format!(
        r"{PEM_HEADER}[ \t]*{PEM_NEWLINE}{encryption_headers}(?:[ \t]*{PEM_NEWLINE})?[ \t]*{PEM_BASE64}{{16,}}(?:[ \t]*{PEM_NEWLINE}[ \t]*{PEM_BASE64}+)*[ \t]*{PEM_NEWLINE}[ \t]*{PEM_FOOTER}"
    );
    let single_line = format!(r"{PEM_HEADER}[ \t]+(?:{PEM_BASE64}{{16,}}[ \t]+)+{PEM_FOOTER}");
    format!("(?:{multi_line}|{single_line})")
}

fn pem_body(block: &str) -> String {
    block
        .replace(PEM_ESCAPED_NEWLINE, "\n")
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with(PEM_MARKER_START) && !line.contains(PEM_HEADER_SEPARATOR))
        .collect()
}

pub(crate) fn is_pem_key_block(c: &Candidate) -> bool {
    !is_doc_placeholder(&pem_body(c.value))
}

fn is_openai_key(c: &Candidate) -> bool {
    has_digit(c.value) && has_mixed_case(c.value) && !is_word_list_token(c.value)
}

fn is_real_token(c: &Candidate) -> bool {
    !is_doc_placeholder(c.value)
        && !is_camel_doc_placeholder(c.value)
        && !is_word_list_token(c.value)
}

/// A random body mixes cases; `abcdefghijklmnopqrstuvwxyz` is a documentation stand-in.
fn is_mixed_case_token(c: &Candidate) -> bool {
    is_real_token(c) && has_mixed_case(c.value)
}

fn is_telegram_token(c: &Candidate) -> bool {
    let body = c
        .value
        .split_once(TELEGRAM_ID_SEPARATOR)
        .map_or(c.value, |(_, body)| body);
    is_real_token(c) && has_mixed_case(body)
}

/// Not the AWS docs key (`…EXAMPLE`) nor a fill placeholder such as `AKIAXXXX…`.
pub(crate) fn is_aws_key_shape(c: &Candidate) -> bool {
    !c.value.ends_with(AWS_DOCS_KEY_SUFFIX) && !is_doc_placeholder(c.value)
}

/// A real key id body is random base32, so it almost always holds a `2`-`7` digit; an
/// all-letter one (`ASIAPACIFIC…`) is left to the tier-2 gates.
fn is_real_aws_key(c: &Candidate) -> bool {
    is_aws_key_shape(c) && has_digit(c.value)
}

/// A real token body, not a camelCase name such as `ghs_helperRegistry…`.
fn is_random_token_body(c: &Candidate) -> bool {
    let body = c
        .value
        .rsplit_once(PREFIX_SEPARATOR)
        .map_or(c.value, |(_, body)| body);
    is_real_token(c) && !is_camel_case_name(body)
}

fn rules() -> Vec<Rule> {
    let specs: Vec<(SecretKind, String, Validator)> = vec![
        (
            SecretKind::PrivateKey,
            private_key_pattern(),
            is_pem_key_block,
        ),
        (
            SecretKind::AwsAccessKey,
            AWS_ACCESS_KEY_PATTERN.into(),
            is_real_aws_key,
        ),
        (
            SecretKind::GitlabToken,
            r"\b(?:gl(?:pat|dt|rt|ptt|cbt|ft|soat|oas|imt)-[A-Za-z0-9_-]{20,}|GR1348941[A-Za-z0-9][A-Za-z0-9_-]{19,})"
                .into(),
            is_real_token,
        ),
        (
            SecretKind::GithubToken,
            r"\bgh[pousr]_[A-Za-z0-9]{36}\b".into(),
            is_random_token_body,
        ),
        (
            SecretKind::GithubToken,
            r"\bgithub_pat_[A-Za-z0-9]{22}_[A-Za-z0-9]{59}\b".into(),
            is_real_token,
        ),
        (
            SecretKind::AnthropicKey,
            r"\bsk-ant-[A-Za-z0-9_-]{20,}".into(),
            is_real_token,
        ),
        (
            SecretKind::OpenAiKey,
            r"\b(?P<secret>sk-(?:(?:proj|svcacct|admin)-[A-Za-z0-9_-]{40,}|[A-Za-z0-9]{48}))(?:[^A-Za-z0-9_-]|$)"
                .into(),
            is_openai_key,
        ),
        (
            SecretKind::SlackToken,
            r"\b(?:xox[baprs]-[0-9]+-[A-Za-z0-9-]{8,}|xapp-[0-9]-[A-Z0-9]+-[0-9]+-[A-Za-z0-9]{8,})"
                .into(),
            is_real_token,
        ),
        (
            SecretKind::SlackToken,
            r"hooks\.slack\.com/services/(?P<secret>[A-Za-z0-9/]{20,})".into(),
            is_real_token,
        ),
        (
            SecretKind::DiscordWebhook,
            r"discord(?:app)?\.com/api/webhooks/\d+/(?P<secret>[A-Za-z0-9_-]{20,})".into(),
            is_mixed_case_token,
        ),
        (
            SecretKind::StripeKey,
            r"\b[sr]k_live_[A-Za-z0-9]{16,}".into(),
            is_random_token_body,
        ),
        (
            SecretKind::StripeKey,
            r"\bwhsec_[A-Za-z0-9]{24,}".into(),
            is_real_token,
        ),
        (
            SecretKind::GoogleApiKey,
            r"\bAIza[0-9A-Za-z_-]{35}".into(),
            is_real_token,
        ),
        (
            SecretKind::GoogleOauthSecret,
            r"\bGOCSPX-[A-Za-z0-9_-]{20,}".into(),
            is_real_token,
        ),
        (
            SecretKind::NpmToken,
            r"\bnpm_[A-Za-z0-9]{36}\b".into(),
            is_random_token_body,
        ),
        (
            SecretKind::HuggingFaceToken,
            r"\bhf_[A-Za-z0-9]{30,}".into(),
            is_random_token_body,
        ),
        (
            SecretKind::SendgridKey,
            r"\bSG\.[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}".into(),
            is_real_token,
        ),
        (
            SecretKind::PypiToken,
            r"\bpypi-AgE[A-Za-z0-9_-]{20,}".into(),
            is_real_token,
        ),
        (
            SecretKind::DigitalOceanToken,
            r"\bdo[por]_v1_[a-f0-9]{64}".into(),
            always,
        ),
        (
            SecretKind::TelegramToken,
            r"\b[0-9]{8,10}:AA[A-Za-z0-9_-]{33}\b".into(),
            is_telegram_token,
        ),
        (
            SecretKind::OpenRouterKey,
            r"\bsk-or-v1-[a-f0-9]{64}\b".into(),
            always,
        ),
        (
            SecretKind::GroqKey,
            r"\bgsk_[A-Za-z0-9]{52}\b".into(),
            is_real_token,
        ),
        (
            SecretKind::XaiKey,
            r"\bxai-[A-Za-z0-9]{80}\b".into(),
            is_real_token,
        ),
        (
            SecretKind::GrafanaToken,
            r"\bglsa_[A-Za-z0-9]{32}_[A-Fa-f0-9]{8}\b".into(),
            is_real_token,
        ),
        (
            SecretKind::ShopifyToken,
            r"\bshp(?:at|ss|ca|pa)_[a-fA-F0-9]{32}\b".into(),
            always,
        ),
        (
            SecretKind::DatabricksToken,
            r"\bdapi[a-f0-9]{32}(?:-[0-9])?\b".into(),
            always,
        ),
        (
            SecretKind::AtlassianToken,
            r"\bATATT3[A-Za-z0-9_=-]{150,}".into(),
            is_real_token,
        ),
        (
            SecretKind::SquareToken,
            r"\b(?:sq0atp-[0-9A-Za-z_-]{22}|sq0csp-[0-9A-Za-z_-]{43})\b".into(),
            is_real_token,
        ),
        (
            SecretKind::Jwt,
            r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{16,}".into(),
            always,
        ),
    ];
    Rule::compile_all(specs, Tier::Hard)
}

#[cfg(test)]
mod tests {
    use super::super::Redactor;

    const FAKE_PEM_BODY: &str = concat!("MII", "EvQIBADANBgkqhkiG9w0BAQEFAASC", "FAKEfake");

    fn redacted(input: &str) -> String {
        Redactor::default().redact(input).text
    }

    #[test]
    fn should_compile_every_tier_one_rule() {
        assert_eq!(super::RULES.len(), 29);
    }

    #[test]
    fn should_redact_each_tier_one_format_with_its_kind() {
        let pem = format!(
            "{} RSA PRIVATE KEY-----\n{FAKE_PEM_BODY}\n-----END RSA PRIVATE KEY-----",
            "-----BEGIN"
        );
        let escaped_pem = format!(
            r"{} PRIVATE KEY-----\n{FAKE_PEM_BODY}\n-----END PRIVATE KEY-----",
            "-----BEGIN"
        );
        let cases = [
            (
                concat!("key AKIA", "FAKEFAKEFAKE2345 here"),
                "aws_access_key",
            ),
            (
                concat!("session ASIA", "FAKEFAKEFAKE2345"),
                "aws_access_key",
            ),
            (concat!("glpat-", "FAKEfakeFAKEfake1234"), "gitlab_token"),
            (concat!("glft-", "FAKEfakeFAKEfake1234"), "gitlab_token"),
            (concat!("GR1348941", "FAKEfakeFAKEfake1234"), "gitlab_token"),
            (
                concat!("ghp_", "FAKEfakeFAKEfakeFAKEfakeFAKEfake1234"),
                "github_token",
            ),
            (
                concat!("ghs_", "FAKEfakeFAKEfakeFAKEfakeFAKEfake1234"),
                "github_token",
            ),
            (
                concat!(
                    "github_pat_",
                    "11FAKEfakeFAKEfake1234_FAKEfake1234FAKEfake",
                    "1234FAKEfake1234FAKE",
                    "fake1234FAKEfake123"
                ),
                "github_token",
            ),
            (
                concat!("sk-ant-", "api03-FAKEfakeFAKEfake1234"),
                "anthropic_key",
            ),
            (
                concat!(
                    "sk-proj-",
                    "FAKEfakeFAKEfake1234",
                    "abcdFAKEfakeFAKEfake",
                    "1234abcd"
                ),
                "openai_key",
            ),
            (
                concat!(
                    "sk-svcacct-",
                    "FAKEfakeFAKEfake1234",
                    "abcdFAKEfakeFAKEfake",
                    "1234abcd"
                ),
                "openai_key",
            ),
            (
                concat!(
                    "sk-",
                    "FAKEfakeFAKEfake1234",
                    "FAKEfakeFAKEfake1234",
                    "FAKEfake"
                ),
                "openai_key",
            ),
            (concat!("xoxb-", "1234-FAKEFAKEfake"), "slack_token"),
            (
                concat!("xapp-", "1-AFAKE0000-1234-FAKEfakeFAKE"),
                "slack_token",
            ),
            (concat!("sk_live_", "FAKEfakeFAKEfake1234"), "stripe_key"),
            (concat!("rk_live_", "FAKEfakeFAKEfake1234"), "stripe_key"),
            (
                concat!(
                    "eyJ",
                    "hbGciOiJIUzI1NiJ9.eyJ",
                    "zdWIiOiJmYWtlIn0.FAKEsignatureFAKE"
                ),
                "jwt",
            ),
            (pem.as_str(), "private_key"),
            (escaped_pem.as_str(), "private_key"),
        ];

        for (input, kind) in cases {
            let text = redacted(input);

            assert!(
                text.contains(&format!("[REDACTED:{kind}]")),
                "expected {kind} for {input:?}, got {text:?}"
            );
        }
    }

    #[test]
    fn should_leave_heuristic_shapes_to_the_gate() {
        for input in [
            "postgres://admin:FakePassw0rd@localhost/db",
            "redis://:FakeRedis1@localhost:6379",
            "aws_secret_access_key = FakeAwsSecret00",
            "Authorization: Bearer FAKEfakeFAKEfake1234",
            concat!("STRIPE_SECRET_KEY=sk_test_", "FAKEfakeFAKEfake1234"),
            concat!("sk-", "FAKEfakeFAKEfake1234FAKEfakeFAKEfake12"),
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_leave_kebab_case_names_that_start_with_a_token_prefix_alone() {
        for input in [
            "git checkout -b sk-1234-fix-login-redirect-v2",
            "uses sk-learn-preprocessing-v2 package",
            "branch sk-fix-login-flow-2024-11-27",
            "pnpm add sk-component-library-v12",
            "feature/sk-2041-refactor-auth-guard",
            "class sk-three-bounce-spinner2x",
            concat!("sk-proj-", "fix-login-redirect-for-the-admin-portal-2024"),
            concat!("the glpat-", "rotation-policy-for-ci-jobs page"),
            concat!("xoxb-", "integration-test-suite-runner"),
            concat!("xoxp-", "migration-plan-v2"),
            concat!("see sk-ant-", "design-tokens-migration-notes"),
            concat!("xapp-", "1-config-loader-module"),
            concat!("xoxb-", "1234-fix-login-flow-for-admins"),
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_leave_kebab_names_with_tech_product_words_alone() {
        for input in [
            concat!("see the glpat-", "scopes-for-GraphQL-API wiki page"),
            concat!("the glpat-", "scopes-for-the-api-and-PostgreSQL-mirror"),
            concat!("glpat-", "expiry-policy-IPv6-runners"),
            concat!("glpat-", "rotation-and-Base64-encoding-notes"),
            concat!("glpat-", "rotation-notes-2024-11-27T10"),
            concat!("Rotamos el glpat-", "del-pipeline-de-QA-en-OpenShift4 ayer"),
            concat!("glpat-", "sync-for-KeycloakRealm2-and-OAuth2-clients"),
            concat!("sk-ant-", "sdk-migration-DynamoDB-notes"),
            concat!("sk-ant-", "api-keys-rotation-runbook-2024Q4"),
            concat!("ver xoxb-", "2-DynamoDB-streams-notes"),
            concat!("xoxb-", "2024-release-notes-MySQL"),
            concat!("xoxp-", "2024-11-27T10-30-standup"),
            concat!(
                "branch sk-proj-",
                "UserService-refactor-2024-Q4-migration-notes-final-DYNAMODB"
            ),
            concat!("GR1348941", "-registration-tokens-deprecated"),
            concat!("GR1348941", "-prefixed registration tokens are deprecated"),
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_stop_a_prefixed_token_redaction_before_trailing_kebab_words() {
        let cases = [
            (
                concat!("glpat-", "FAKEfakeFAKEfake1234-rotation-notes"),
                "[REDACTED:gitlab_token]-rotation-notes",
            ),
            (
                concat!("GR1348941", "FAKEfakeFAKEfake1234-runner-setup"),
                "[REDACTED:gitlab_token]-runner-setup",
            ),
            (
                concat!("sk-ant-", "api03-FAKEfakeFAKEfake1234-migration-notes"),
                "[REDACTED:anthropic_key]-migration-notes",
            ),
            (
                concat!("GOCSPX-", "FAKEfakeFAKEfakeFAKE12-client-secret"),
                "[REDACTED:google_oauth_secret]-client-secret",
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(redacted(input), expected, "{input}");
        }
        assert_eq!(
            redacted(concat!("glpat-", "Abcdefghijklmnopqrst-example")),
            concat!("glpat-", "Abcdefghijklmnopqrst-example")
        );
    }

    #[test]
    fn should_still_redact_prefixed_tokens_whose_body_holds_dashes() {
        let cases = [
            (concat!("glpat-", "FAKEfakeFAKEfake1234"), "gitlab_token"),
            (concat!("glpat-", "FAKE-fakeFAKEfake1234"), "gitlab_token"),
            (concat!("GR1348941", "FAKEfakeFAKEfake1234"), "gitlab_token"),
            (concat!("GR1348941", "Ab1cD2eF3gH4iJ5kL6mN"), "gitlab_token"),
            (
                concat!("sk-ant-", "api03-FAKEfakeFAKEfake1234"),
                "anthropic_key",
            ),
            (
                concat!("GOCSPX-", "FAKEfakeFAKEfakeFAKE12"),
                "google_oauth_secret",
            ),
            (concat!("xoxb-", "1234-FAKEFAKEfake"), "slack_token"),
        ];

        for (input, kind) in cases {
            assert_eq!(redacted(input), format!("[REDACTED:{kind}]"), "{input}");
        }
    }

    #[test]
    fn should_leave_stripe_and_npm_prefixed_identifiers_alone() {
        for input in [
            concat!("const sk_live_", "ModeEnabledForCheckoutFlow = true;"),
            concat!("if (sk_live_", "checkoutSessionEnabled2) {}"),
            concat!("npm_", "PackageJsonDependenciesResolverV2Test"),
        ] {
            assert_eq!(redacted(input), input);
        }
        assert_eq!(
            redacted(&format!("npm_{}", "FAKEfake12".repeat(4)[..36].to_owned())),
            "[REDACTED:npm_token]"
        );
    }

    #[test]
    fn should_leave_documentation_placeholders_of_prefixed_tokens_alone() {
        for input in [
            concat!("export SLACK_BOT_TOKEN=xoxb-", "your-bot-token"),
            concat!("STRIPE_SECRET_KEY=sk_live_", "xxxxxxxxxxxxxxxxxxxxxxxx"),
            concat!(
                "git clone https://oauth2:glpat-",
                "xxxxxxxxxxxxxxxxxxxx@gitlab.com/group/repo.git"
            ),
            concat!("GITLAB_TOKEN=glpat-", "your-token-here-0000"),
            "Authorization: Bearer eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9...",
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_leave_aws_key_id_placeholders_and_uppercase_words_alone() {
        for input in [
            concat!("AWS_ACCESS_KEY_ID=AKIA", "XXXXXXXXXXXXXXXX"),
            concat!("AWS_ACCESS_KEY_ID=AKIA", "0000000000000000"),
            concat!("aws_access_key_id = AKIA", "YOURACCESSKEYID1"),
            concat!("AWS_ACCESS_KEY_ID=AKIA", "IOSFODNN7EXAMPLE"),
            concat!("La tabla DynamoDB ASIA", "PACIFICSOUTHEAST se replica"),
            concat!("pedido ASIA", "TICODELIVERY2024 enviado"),
            concat!("s3://bucket/AKIA", "PROFILEPICTURE01.png"),
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_leave_kebab_names_with_lower_camel_segments_alone() {
        for input in [
            concat!(
                "sk-proj-",
                "updateUserProfile-handler-refactor-2024-and-more-notes"
            ),
            concat!(
                "the glpat-",
                "scopes-readApi-writeRepository-explained-in-wiki"
            ),
            concat!("xoxb-", "1234-sendMessage-handler-retryPolicy"),
            concat!("see sk-ant-", "sdkClient-migration-notes-v2"),
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_leave_placeholders_of_fixed_shape_tokens_alone() {
        let sendgrid = format!("SG.{}.{}", "x".repeat(22), "y".repeat(43));
        let discord = concat!(
            "https://discord.com/api/webhooks/123456789012345678/",
            "abcdefghijklmnopqrstuvwxyz"
        );
        let telegram = format!("1234567890:{}", "A".repeat(35));
        for input in [
            sendgrid.as_str(),
            discord,
            telegram.as_str(),
            concat!("sk_live_", "ReplaceMeWithTheRealKey1"),
            concat!("GOCSPX-", "yourClientSecretGoesHere123"),
            concat!("AIza", "SyDummyKeyForDoc", "sReplaceMeNow1234567"),
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_still_redact_random_fixed_shape_tokens() {
        let cases = [
            (
                format!(
                    "SG.{}.{}",
                    "FAKEfake12".repeat(3)[..22].to_owned(),
                    "FAKEfake12".repeat(5)[..43].to_owned()
                ),
                "sendgrid_key",
            ),
            (
                format!(
                    "discord.com/api/webhooks/123456789012345678/{}",
                    "FAKEfake12".repeat(3)
                ),
                "discord_webhook",
            ),
            (
                format!("1234567890:AA{}", "FAKEfake12".repeat(4)[..33].to_owned()),
                "telegram_token",
            ),
            (format!("pypi-AgE{}", "FAKEfake12".repeat(3)), "pypi_token"),
            (
                format!("AIzaSy{}", "FAKEfake12".repeat(4)[..33].to_owned()),
                "google_api_key",
            ),
        ];

        for (input, kind) in cases {
            let text = redacted(&input);

            assert!(
                text.contains(&format!("[REDACTED:{kind}]")),
                "expected {kind} for {input:?}, got {text:?}"
            );
        }
    }

    #[test]
    fn should_redact_well_known_provider_keys() {
        let hex64 = "0123456789abcdef".repeat(4);
        let hex32 = "0123456789abcdef".repeat(2);
        let alnum52 = "FAKEfake1234".repeat(5);
        let cases = [
            (
                format!("OpenRouter key: sk-or-v1-{hex64}"),
                "openrouter_key",
            ),
            (format!("-e GROQ=gsk_{}", &alnum52[..52]), "groq_key"),
            (format!("xai-{}", "FAKEfake12".repeat(8)), "xai_key"),
            (
                format!("glsa_{}_0a1b2c3d", "FAKEfake".repeat(4)),
                "grafana_token",
            ),
            (format!("shpat_{hex32}"), "shopify_token"),
            (format!("shpss_{hex32}"), "shopify_token"),
            (format!("DATABRICKS_TOKEN=dapi{hex32}"), "databricks_token"),
            (
                format!("ATATT3{}", "xFfGF0FAKEfake1234".repeat(10)),
                "atlassian_token",
            ),
            (
                format!("sq0atp-{}", "FAKEfake1234FAKEfake12"),
                "square_token",
            ),
            (
                format!(
                    "sq0csp-{}",
                    concat!("FAKEfake1234FAKEfake", "1234FAKEfake1234FAKEfak")
                ),
                "square_token",
            ),
        ];

        for (input, kind) in cases {
            let text = redacted(&input);

            assert!(
                text.contains(&format!("[REDACTED:{kind}]")),
                "expected {kind} for {input:?}, got {text:?}"
            );
        }
    }

    #[test]
    fn should_redact_a_pem_key_only_when_the_whole_block_is_present() {
        for input in [
            concat!(
                "Gotcha: the PEM must start with -----BEGIN",
                " RSA PRIVATE KEY-----",
                " otherwise jsonwebtoken throws. Fix: convert with openssl rsa, decided to keep RS256."
            ),
            concat!(
                "The file starts with -----BEGIN",
                " PRIVATE KEY----- and ends with -----END PRIVATE KEY----- in PKCS8."
            ),
            &format!(
                "{} PRIVATE KEY-----\n{FAKE_PEM_BODY}\nFAKEfake and the rest of the note",
                "-----BEGIN"
            ),
            concat!(
                "-----BEGIN",
                " PRIVATE KEY-----\nYOUR_KEY_HERE\n-----END PRIVATE KEY-----"
            ),
            concat!(
                "-----BEGIN",
                " PRIVATE KEY-----\nPaste the contents of the downloaded key file here\n-----END PRIVATE KEY-----"
            ),
            concat!(
                "-----BEGIN",
                " PRIVATE KEY-----",
                "\nXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX\n-----END PRIVATE KEY-----"
            ),
        ] {
            assert_eq!(redacted(input), input);
        }
    }

    #[test]
    fn should_redact_the_body_of_an_encrypted_pem_key_with_headers() {
        let input = format!(
            "{} RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,FAKE00\n\n{FAKE_PEM_BODY}\n-----END RSA PRIVATE KEY-----\nnext line",
            "-----BEGIN"
        );

        assert_eq!(redacted(&input), "[REDACTED:private_key]\nnext line");
    }
}
