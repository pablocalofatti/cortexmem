use regex::Regex;

const SECRET_GROUP_PREFIX: &str = "secret";
const KEY_GROUP: &str = "key";
pub(crate) const MARKER_PREFIX: &str = "[REDACTED:";
const CONTEXT_CHARS: usize = 24;
const ELLIPSIS: char = '…';
pub(crate) const MIN_BARE_VALUE_LEN: usize = 3;
const BARE_SECRET_GROUP: &str = "secret";
const BACKTICK: char = '`';
const URL_QUERY_STARTS: &[char] = &['?', '&'];
const MEMBER_MODIFIERS: &[&str] = &["private", "readonly", "public", "protected"];
pub(crate) const ARN_PREFIX: &str = "arn:";
const TEMPLATE_KEY_OPENERS: &[&str] = &["${", "%{", "#{"];
const MASK_CHAR: char = '*';
const MAX_MASK_CHARS: usize = 12;
const SHORT_SECRET_CHARS: usize = 8;
const LONG_SECRET_CHARS: usize = 16;
const KEBAB_SEPARATOR: char = '-';
const MIN_TRAILING_WORD_LEN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    PrivateKey,
    ConnectionString,
    AwsAccessKey,
    GitlabToken,
    GithubToken,
    AnthropicKey,
    OpenAiKey,
    SlackToken,
    AzureKey,
    Cookie,
    StripeKey,
    AwsSecretKey,
    TelegramToken,
    GoogleApiKey,
    GoogleOauthSecret,
    NpmToken,
    HuggingFaceToken,
    SendgridKey,
    PypiToken,
    DigitalOceanToken,
    Jwt,
    DiscordWebhook,
    BasicAuth,
    BearerToken,
    OpenRouterKey,
    GroqKey,
    XaiKey,
    GrafanaToken,
    ShopifyToken,
    DatabricksToken,
    AtlassianToken,
    SquareToken,
    ApiKey,
    Assignment,
    Custom,
}

impl SecretKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::PrivateKey => "private_key",
            Self::ConnectionString => "connection_string",
            Self::AwsAccessKey => "aws_access_key",
            Self::GitlabToken => "gitlab_token",
            Self::GithubToken => "github_token",
            Self::AnthropicKey => "anthropic_key",
            Self::OpenAiKey => "openai_key",
            Self::SlackToken => "slack_token",
            Self::AzureKey => "azure_key",
            Self::Cookie => "cookie",
            Self::StripeKey => "stripe_key",
            Self::AwsSecretKey => "aws_secret_key",
            Self::TelegramToken => "telegram_token",
            Self::GoogleApiKey => "google_api_key",
            Self::GoogleOauthSecret => "google_oauth_secret",
            Self::NpmToken => "npm_token",
            Self::HuggingFaceToken => "huggingface_token",
            Self::SendgridKey => "sendgrid_key",
            Self::PypiToken => "pypi_token",
            Self::DigitalOceanToken => "digitalocean_token",
            Self::Jwt => "jwt",
            Self::DiscordWebhook => "discord_webhook",
            Self::BasicAuth => "basic_auth",
            Self::BearerToken => "bearer_token",
            Self::OpenRouterKey => "openrouter_key",
            Self::GroqKey => "groq_key",
            Self::XaiKey => "xai_key",
            Self::GrafanaToken => "grafana_token",
            Self::ShopifyToken => "shopify_token",
            Self::DatabricksToken => "databricks_token",
            Self::AtlassianToken => "atlassian_token",
            Self::SquareToken => "square_token",
            Self::ApiKey => "api_key",
            Self::Assignment => "secret_assignment",
            Self::Custom => "custom",
        }
    }
}

/// Whether a rule may destroy text at save time (`Hard`, tier 1) or only flags text at the
/// export, git-sync and cloud gates (`Soft`, tier 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tier {
    Hard,
    Soft,
}

pub(crate) struct Candidate<'a> {
    pub(crate) key: Option<&'a str>,
    pub(crate) value: &'a str,
    pub(crate) following: &'a str,
    pub(crate) quoted: bool,
    pub(crate) standalone_line: bool,
    pub(crate) member_declaration: bool,
    pub(crate) inside_template: bool,
}

pub(crate) type Validator = fn(&Candidate) -> bool;

struct Hit {
    start: usize,
    end: usize,
    kind: SecretKind,
    hard: bool,
}

#[derive(Clone)]
pub(crate) struct Rule {
    kind: SecretKind,
    regex: Regex,
    secret_groups: Vec<usize>,
    bare_group: Option<usize>,
    validate: Validator,
    tier: Tier,
}

impl Rule {
    pub(crate) fn compile(
        kind: SecretKind,
        pattern: &str,
        validate: Validator,
        tier: Tier,
    ) -> Option<Self> {
        match Regex::new(pattern) {
            Ok(regex) => {
                let secret_groups = regex
                    .capture_names()
                    .enumerate()
                    .filter_map(|(i, name)| {
                        name.filter(|n| n.starts_with(SECRET_GROUP_PREFIX))
                            .map(|_| i)
                    })
                    .collect();
                let bare_group = (kind == SecretKind::Assignment)
                    .then(|| {
                        regex
                            .capture_names()
                            .position(|name| name == Some(BARE_SECRET_GROUP))
                    })
                    .flatten();
                Some(Self {
                    kind,
                    regex,
                    secret_groups,
                    bare_group,
                    validate,
                    tier,
                })
            }
            Err(e) => {
                tracing::error!("Ignoring invalid secret pattern for {}: {e}", kind.label());
                None
            }
        }
    }

    pub(crate) fn compile_all(
        specs: Vec<(SecretKind, String, Validator)>,
        tier: Tier,
    ) -> Vec<Self> {
        specs
            .into_iter()
            .filter_map(|(kind, pattern, validate)| Self::compile(kind, &pattern, validate, tier))
            .collect()
    }

    fn collect(&self, text: &str, hits: &mut Vec<Hit>) {
        for caps in self.regex.captures_iter(text) {
            let span = self
                .secret_groups
                .iter()
                .find_map(|&i| caps.get(i).map(|m| (i, m)))
                .or_else(|| caps.get(0).map(|m| (0, m)));
            let Some((group, m)) = span else { continue };
            let (start, mut end) = (m.start(), m.end());
            let key = caps.name(KEY_GROUP);
            if Some(group) == self.bare_group {
                end = without_closing_backtick(text, start, end);
                let extended = unbalanced_quote_end(text, start, end)
                    .or_else(|| ampersand_tail_end(text, key.map(|k| k.start()), start, end));
                match extended {
                    Some(extended) => end = extended,
                    None if end - start < MIN_BARE_VALUE_LEN => continue,
                    None => {}
                }
            }
            let matched_end = end;
            if group == 0 && self.tier == Tier::Hard {
                end = self.without_trailing_words(text, start, end);
            }
            if key.is_some_and(|k| is_inside_arn(text, k.start())) {
                continue;
            }
            let candidate = Candidate {
                key: key.map(|k| k.as_str()),
                value: &text[start..end],
                following: &text[end..],
                quoted: is_quoted(text, start, end),
                standalone_line: key.is_some_and(|k| is_standalone_line(text, k.start(), end)),
                member_declaration: key.is_some_and(|k| is_member_declaration(text, k.start())),
                inside_template: key.is_some_and(|k| is_template_key(text, k.start())),
            };
            if candidate.value.is_empty()
                || candidate.value.starts_with(MARKER_PREFIX)
                || !(self.validate)(&candidate)
                || !self.validates_untrimmed(text, start, (end, matched_end))
            {
                continue;
            }
            if hits.iter().any(|h| h.start < end && start < h.end) {
                continue;
            }
            hits.push(Hit {
                start,
                end,
                kind: self.kind,
                hard: self.tier == Tier::Hard,
            });
        }
    }
}

impl Rule {
    /// `glpat-<token>-rotation-notes`: drop trailing `-word` segments while what is left still
    /// matches the whole token shape, so the redaction never swallows the words after a token.
    fn without_trailing_words(&self, text: &str, start: usize, end: usize) -> usize {
        let mut end = end;
        while let Some(dash) = text[start..end].rfind(KEBAB_SEPARATOR) {
            let word = &text[start + dash + 1..end];
            let is_word = word.len() >= MIN_TRAILING_WORD_LEN
                && word.chars().all(|ch| ch.is_ascii_lowercase());
            let shorter = start + dash;
            if !is_word || !self.matches_exactly(&text[start..shorter]) {
                break;
            }
            end = shorter;
        }
        end
    }

    /// A trimmed hit keeps the exemptions of the full match, such as a doc placeholder word.
    fn validates_untrimmed(&self, text: &str, start: usize, ends: (usize, usize)) -> bool {
        let (end, matched_end) = ends;
        end == matched_end
            || (self.validate)(&Candidate {
                key: None,
                value: &text[start..matched_end],
                following: &text[matched_end..],
                quoted: is_quoted(text, start, matched_end),
                standalone_line: false,
                member_declaration: false,
                inside_template: false,
            })
    }

    fn matches_exactly(&self, value: &str) -> bool {
        self.regex
            .find(value)
            .is_some_and(|m| m.start() == 0 && m.end() == value.len())
    }
}

fn unbalanced_quote_end(text: &str, value_start: usize, value_end: usize) -> Option<usize> {
    let quote = text[value_end..]
        .chars()
        .next()
        .filter(|ch| matches!(ch, '"' | '\''))?;
    let line_start = text[..value_start].rfind('\n').map_or(0, |i| i + 1);
    let after_quote = value_end + quote.len_utf8();
    let line_end = text[after_quote..]
        .find('\n')
        .map_or(text.len(), |i| after_quote + i);
    let opened_before = text[line_start..value_start].matches(quote).count() % 2 == 1;
    if opened_before || text[after_quote..line_end].contains(quote) {
        return None;
    }
    Some(
        text[after_quote..line_end]
            .find(char::is_whitespace)
            .map_or(line_end, |i| after_quote + i),
    )
}

fn without_closing_backtick(text: &str, value_start: usize, value_end: usize) -> usize {
    let Some(trimmed) = text[value_start..value_end].strip_suffix(BACKTICK) else {
        return value_end;
    };
    let line_start = text[..value_start].rfind('\n').map_or(0, |i| i + 1);
    let opened_before = text[line_start..value_start].matches(BACKTICK).count() % 2 == 1;
    if opened_before && !trimmed.is_empty() {
        value_start + trimmed.len()
    } else {
        value_end
    }
}

fn is_url_query_key(text: &str, key_start: Option<usize>) -> bool {
    key_start
        .and_then(|k| text[..k].chars().next_back())
        .is_some_and(|ch| URL_QUERY_STARTS.contains(&ch))
}

fn starts_with_query_parameter(rest: &str) -> bool {
    let Some((name, _)) = rest.split_once('=') else {
        return false;
    };
    super::values::is_identifier(name)
}

fn ampersand_tail_end(
    text: &str,
    key_start: Option<usize>,
    value_start: usize,
    value_end: usize,
) -> Option<usize> {
    let rest = text[value_end..].strip_prefix('&')?;
    if is_url_query_key(text, key_start) {
        return None;
    }
    let short = value_end - value_start < MIN_BARE_VALUE_LEN;
    if !short && starts_with_query_parameter(rest) {
        return None;
    }
    let after = value_end + 1;
    Some(
        text[after..]
            .find(char::is_whitespace)
            .map_or(text.len(), |i| after + i),
    )
}

fn line_before(text: &str, key_start: usize) -> &str {
    let line_start = text[..key_start].rfind('\n').map_or(0, |i| i + 1);
    &text[line_start..key_start]
}

fn is_member_declaration(text: &str, key_start: usize) -> bool {
    line_before(text, key_start)
        .split_whitespace()
        .next_back()
        .is_some_and(|word| MEMBER_MODIFIERS.contains(&word))
}

fn is_template_key(text: &str, key_start: usize) -> bool {
    let before = line_before(text, key_start).trim_end();
    TEMPLATE_KEY_OPENERS.iter().any(|o| before.ends_with(o))
}

fn is_inside_arn(text: &str, key_start: usize) -> bool {
    let token_start = text[..key_start]
        .rfind(|ch: char| ch.is_whitespace() || matches!(ch, '=' | '"' | '\'' | ','))
        .map_or(0, |i| i + 1);
    token_start < key_start && text[token_start..key_start].starts_with(ARN_PREFIX)
}

fn is_quoted(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].trim_start_matches('\\').chars().next();
    matches!(
        (before, after),
        (Some('"'), Some('"')) | (Some('\''), Some('\'')) | (Some('`'), Some('`'))
    )
}

fn is_standalone_line(text: &str, key_start: usize, value_end: usize) -> bool {
    let line_start = text[..key_start].rfind('\n').map_or(0, |i| i + 1);
    let prefix = &text[line_start..key_start];
    let rest = text[value_end..].split('\n').next().unwrap_or_default();
    prefix
        .chars()
        .all(|ch| ch.is_whitespace() || matches!(ch, '-' | '"' | '\'' | '*'))
        && rest.trim().is_empty()
}

pub(crate) fn always(_: &Candidate) -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionFinding {
    pub kind: SecretKind,
    /// `true` for a tier-1 format (or a `[redaction]` user pattern): redacted at save time and
    /// never allowed through a gate.
    pub hard: bool,
    /// The text around the finding with the secret replaced by its marker.
    pub context: String,
    /// The same text before redaction, with the secret partly masked.
    pub masked_original: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redaction {
    pub text: String,
    pub count: usize,
    pub findings: Vec<RedactionFinding>,
}

impl Redaction {
    pub(crate) fn unchanged(input: &str) -> Self {
        Self {
            text: input.to_string(),
            count: 0,
            findings: Vec::new(),
        }
    }
}

fn context_around(text: &str, start: usize, end: usize) -> String {
    let left = text[..start]
        .char_indices()
        .rev()
        .nth(CONTEXT_CHARS - 1)
        .map_or(0, |(i, _)| i);
    let right = text[end..]
        .char_indices()
        .nth(CONTEXT_CHARS)
        .map_or(text.len(), |(i, _)| end + i);
    let mut out = String::with_capacity(right - left + 2 * ELLIPSIS.len_utf8());
    if left > 0 {
        out.push(ELLIPSIS);
    }
    out.push_str(&text[left..right].replace(['\n', '\r', '\t'], " "));
    if right < text.len() {
        out.push(ELLIPSIS);
    }
    out
}

/// Masks a secret for display: short values are fully starred, longer ones keep one or two
/// leading characters so the reader can tell a credential from a code reference.
pub(crate) fn mask_secret(value: &str) -> String {
    let len = value.chars().count();
    let shown = if len >= LONG_SECRET_CHARS {
        2
    } else if len >= SHORT_SECRET_CHARS {
        1
    } else {
        0
    };
    let stars = (len - shown).min(MAX_MASK_CHARS);
    value
        .chars()
        .take(shown)
        .chain(std::iter::repeat_n(MASK_CHAR, stars))
        .collect()
}

fn splice_hits<F>(input: &str, hits: &[Hit], replacement: F) -> (String, Vec<(usize, usize)>)
where
    F: Fn(&Hit) -> String,
{
    let mut text = String::with_capacity(input.len());
    let mut spans = Vec::with_capacity(hits.len());
    let mut last = 0;
    for hit in hits {
        text.push_str(&input[last..hit.start]);
        let start = text.len();
        text.push_str(&replacement(hit));
        spans.push((start, text.len()));
        last = hit.end;
    }
    text.push_str(&input[last..]);
    (text, spans)
}

fn apply_hits(input: &str, mut hits: Vec<Hit>) -> Redaction {
    if hits.is_empty() {
        return Redaction::unchanged(input);
    }
    hits.sort_by_key(|h| h.start);
    let (text, markers) = splice_hits(input, &hits, |hit| {
        format!("{MARKER_PREFIX}{}]", hit.kind.label())
    });
    let (masked, masked_spans) =
        splice_hits(input, &hits, |hit| mask_secret(&input[hit.start..hit.end]));
    let findings = hits
        .iter()
        .zip(markers.iter().zip(&masked_spans))
        .map(|(hit, (marker, masked_span))| RedactionFinding {
            kind: hit.kind,
            hard: hit.hard,
            context: context_around(&text, marker.0, marker.1),
            masked_original: context_around(&masked, masked_span.0, masked_span.1),
        })
        .collect();
    Redaction {
        text,
        count: hits.len(),
        findings,
    }
}

/// Runs `rules` in order over `input` (an earlier rule wins an overlapping match) and replaces
/// every hit with its `[REDACTED:<kind>]` marker.
pub(crate) fn redact_with<'a>(input: &str, rules: impl IntoIterator<Item = &'a Rule>) -> Redaction {
    apply_hits(input, collect_hits(input, rules))
}

fn collect_hits<'a>(input: &str, rules: impl IntoIterator<Item = &'a Rule>) -> Vec<Hit> {
    let mut hits = Vec::new();
    for rule in rules {
        rule.collect(input, &mut hits);
    }
    hits
}

/// The raw text of every hit, hard or soft.
pub(crate) fn secret_values_with<'a, 'r>(
    input: &'a str,
    rules: impl IntoIterator<Item = &'r Rule>,
) -> Vec<&'a str> {
    collect_hits(input, rules)
        .into_iter()
        .map(|hit| &input[hit.start..hit.end])
        .collect()
}

/// The raw text of every heuristic (non-hard) hit, for comparing two revisions of a row.
pub(crate) fn soft_values_with<'a, 'r>(
    input: &'a str,
    rules: impl IntoIterator<Item = &'r Rule>,
) -> Vec<&'a str> {
    collect_hits(input, rules)
        .into_iter()
        .filter(|hit| !hit.hard)
        .map(|hit| &input[hit.start..hit.end])
        .collect()
}

pub(crate) fn redact_json_with(
    value: &serde_json::Value,
    redact: &dyn Fn(&str) -> Redaction,
    findings: &mut Vec<RedactionFinding>,
) -> serde_json::Value {
    match value {
        serde_json::Value::String(s) => {
            let r = redact(s);
            findings.extend(r.findings);
            serde_json::Value::String(r.text)
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .iter()
                .map(|v| redact_json_with(v, redact, findings))
                .collect(),
        ),
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), redact_json_with(v, redact, findings)))
                .collect(),
        ),
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            value.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_star_short_secrets_completely() {
        assert_eq!(mask_secret("hunter2"), "*******");
    }

    #[test]
    fn should_keep_leading_characters_of_longer_secrets_and_cap_the_stars() {
        assert_eq!(mask_secret("FakePassw0rd"), "F***********");
        assert_eq!(
            mask_secret("FAKEfakeFAKEfake1234FAKEfake"),
            "FA************"
        );
    }
}
