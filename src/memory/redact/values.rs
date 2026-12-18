const PLACEHOLDER_VALUES: &[&str] = &[
    "true",
    "false",
    "null",
    "none",
    "nil",
    "undefined",
    "required",
    "optional",
    "redacted",
];
const TEMPLATE_OPENERS: &[&str] = &["${{", "{{", "{%", "<%"];
const YAML_TAG_PREFIXES: &[&str] = &["!!", "!"];
const YAML_TAG_WITH_DIGITS: &[&str] = &["Base64"];
const YAML_BLOCK_INDICATORS: &[&str] = &["|", "|-", "|+", ">", ">-", ">+"];
const MIN_MEMBER_SEGMENTS: usize = 2;
const GENERIC_OPEN: char = '<';
const GENERIC_CLOSE: char = '>';
const PORT_TERMINATORS: &[char] = &['/', '?', '#'];
const DOC_PLACEHOLDER_WORDS: &[&str] = &["your", "token", "here", "example"];
const FILL_CHARS: &[char] = &['x', 'X', '*', '0'];
const MIN_FILL_SEGMENT_LEN: usize = 8;
const WORD_SEPARATORS: &[char] = &['-', '_'];
const TRUNCATION_SUFFIX: &str = "...";
const PRINTF_FLAGS: &[char] = &['-', '+', '#', ' ', '0'];
const FORMAT_SPEC_SEPARATORS: &[char] = &[':', '!'];
const SWIFT_INTERPOLATION_OPEN: &str = "\\(";
const MAX_WORD_SEGMENT_LEN: usize = 20;
const MAX_ALPHANUMERIC_WORD_LEN: usize = 10;
const MAX_ACRONYM_LEN: usize = 8;
const MIN_ACRONYM_TAIL_LEN: usize = 2;
const MAX_ACRONYM_TAIL_LEN: usize = 4;
const MAX_TRAILING_DIGITS: usize = 4;
const MAX_SHORT_WORD_LOWERCASE: usize = 2;
const MAX_DATE_PART_DIGITS: usize = 4;
const MAX_ALPHANUMERIC_ACRONYM_LEN: usize = 4;
const MAX_CAPITALIZED_LEAD: usize = 2;
const MIN_LOWERCASE_RUN: usize = 2;
const MIN_WORD_LIST_SEGMENTS: usize = 2;
const CAMEL_DOC_WORDS: &[&str] = &["your", "here", "replace", "dummy", "placeholder", "example"];
const PASSWORD_PLACEHOLDERS: &[&str] = &[
    "password",
    "pass",
    "passwd",
    "pwd",
    "your_password",
    "your-password",
    "yourpassword",
];

pub(crate) fn has_digit(value: &str) -> bool {
    value.chars().any(|ch| ch.is_ascii_digit())
}

pub(crate) fn has_mixed_case(value: &str) -> bool {
    value.chars().skip(1).any(|ch| ch.is_ascii_uppercase())
        && value.chars().any(|ch| ch.is_ascii_lowercase())
}

pub(crate) fn has_letter_and_strong_shape(value: &str) -> bool {
    value.chars().any(|ch| ch.is_ascii_alphabetic()) && (has_digit(value) || has_mixed_case(value))
}

pub(crate) fn is_identifier(segment: &str) -> bool {
    let mut chars = segment.chars();
    chars
        .next()
        .is_some_and(|ch| ch == '_' || ch.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

fn strip_generic_arguments(segment: &str) -> &str {
    match segment.split_once(GENERIC_OPEN) {
        Some((name, args)) if args.ends_with(GENERIC_CLOSE) => name,
        _ => segment,
    }
}

pub(crate) fn is_member_access(value: &str) -> bool {
    let segments: Vec<&str> = value.split('.').collect();
    segments.len() >= MIN_MEMBER_SEGMENTS
        && !has_digit(value)
        && segments.iter().all(|seg| is_identifier(seg))
}

pub(crate) fn is_function_call(value: &str) -> bool {
    let Some((callee, _)) = value.split_once('(') else {
        return false;
    };
    !callee.is_empty()
        && callee
            .split(['.', ':'])
            .filter(|seg| !seg.is_empty())
            .all(|seg| is_identifier(strip_generic_arguments(seg)))
}

fn is_env_var_name(name: &str, allow_lowercase: bool) -> bool {
    let mut chars = name.chars();
    let valid = |ch: char| {
        ch == '_' || ch.is_ascii_uppercase() || (allow_lowercase && ch.is_ascii_lowercase())
    };
    chars.next().is_some_and(valid) && chars.all(|ch| valid(ch) || ch.is_ascii_digit())
}

pub(crate) fn is_yaml_tag(value: &str) -> bool {
    let Some(name) = YAML_TAG_PREFIXES
        .iter()
        .find_map(|prefix| value.strip_prefix(prefix))
    else {
        return false;
    };
    let starts_with_letter = name.starts_with(|ch: char| ch.is_ascii_alphabetic());
    let all_word_chars = name
        .chars()
        .all(|ch| ch == '_' || ch.is_ascii_alphanumeric());
    starts_with_letter
        && all_word_chars
        && (!has_digit(name) || YAML_TAG_WITH_DIGITS.contains(&name))
}

fn is_truncated_template(value: &str) -> bool {
    TEMPLATE_OPENERS
        .iter()
        .find_map(|opener| value.strip_prefix(opener))
        .is_some_and(|rest| {
            rest.chars()
                .all(|ch| ch == '_' || ch == '.' || ch == '=' || ch.is_ascii_alphanumeric())
        })
}

fn is_wrapped(value: &str, open: &str, close: &str) -> bool {
    value.len() > open.len() + close.len() && value.starts_with(open) && value.ends_with(close)
}

fn is_format_placeholder(value: &str) -> bool {
    let wrapped_identifier = |open: &str, close: &str| {
        is_wrapped(value, open, close)
            && is_identifier(&value[open.len()..value.len() - close.len()])
    };
    wrapped_identifier("{", "}")
        || wrapped_identifier("%(", ")s")
        || is_wrapped(value, "#{", "}")
        || is_wrapped(value, "$(", ")")
}

pub(crate) fn is_template(value: &str) -> bool {
    if is_wrapped(value, "${", "}")
        || is_wrapped(value, "{{", "}}")
        || is_wrapped(value, "<", ">")
        || is_format_placeholder(value)
        || is_truncated_template(value)
    {
        return true;
    }
    if is_wrapped(value, "%", "%") {
        return is_env_var_name(&value[1..value.len() - 1], true);
    }
    value
        .strip_prefix('$')
        .is_some_and(|name| is_env_var_name(name, false))
}

pub(crate) fn is_placeholder(value: &str) -> bool {
    let lowered = value.to_ascii_lowercase();
    if PLACEHOLDER_VALUES.contains(&lowered.as_str()) {
        return true;
    }
    if is_template(value) {
        return true;
    }
    if YAML_BLOCK_INDICATORS.contains(&value) || is_yaml_tag(value) {
        return true;
    }
    value.chars().all(|c| matches!(c, '*' | 'x' | 'X' | '.'))
}

fn has_fill_run(value: &str) -> bool {
    let mut run = 0;
    value.chars().any(|ch| {
        run = if FILL_CHARS.contains(&ch) { run + 1 } else { 0 };
        run >= MIN_FILL_SEGMENT_LEN
    })
}

/// A documentation stand-in for a prefixed token: a run of `x`/`*`/`0` fill, a word such as
/// `your` or `token`, or an example cut short with `...`.
pub(crate) fn is_doc_placeholder(value: &str) -> bool {
    value.ends_with(TRUNCATION_SUFFIX)
        || has_fill_run(value)
        || value.split(WORD_SEPARATORS).any(|seg| {
            DOC_PLACEHOLDER_WORDS
                .iter()
                .any(|word| seg.eq_ignore_ascii_case(word))
                || (seg.len() >= MIN_FILL_SEGMENT_LEN
                    && seg.chars().all(|ch| FILL_CHARS.contains(&ch)))
        })
}

/// Lowercase words joined by `-` or `_` with no digit, e.g. `access_token_from_login`.
pub(crate) fn is_lowercase_word_list(value: &str) -> bool {
    value.contains(WORD_SEPARATORS)
        && value
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || WORD_SEPARATORS.contains(&ch))
}

fn is_printf_verb(value: &str) -> bool {
    let Some(rest) = value.strip_prefix('%') else {
        return false;
    };
    let verb = rest
        .trim_start_matches(PRINTF_FLAGS)
        .trim_start_matches(|ch: char| ch.is_ascii_digit());
    verb.len() == 1 && verb.chars().all(|ch| ch.is_ascii_alphabetic())
}

fn is_indexed_segment(segment: &str) -> bool {
    let name_end = segment.find('[').unwrap_or(segment.len());
    let (name, subscripts) = segment.split_at(name_end);
    is_identifier(name)
        && (subscripts.is_empty() || (subscripts.ends_with(']') && !subscripts.contains(' ')))
}

fn is_member_path(inner: &str) -> bool {
    inner.split('.').all(is_indexed_segment)
}

fn is_brace_placeholder(value: &str) -> bool {
    let Some(inner) = value
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return false;
    };
    let name = inner
        .split(FORMAT_SPEC_SEPARATORS)
        .next()
        .unwrap_or_default();
    name.is_empty()
        || name.chars().all(|ch| ch.is_ascii_digit())
        || name.strip_prefix('$').is_some_and(is_identifier)
        || is_member_path(name)
        || is_call_expression(name)
}

fn is_call_expression(value: &str) -> bool {
    value.ends_with(')')
        && !value.contains(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\''))
        && is_function_call(value)
}

fn is_swift_interpolation(value: &str) -> bool {
    value
        .strip_prefix(SWIFT_INTERPOLATION_OPEN)
        .and_then(|rest| rest.strip_suffix(')'))
        .is_some_and(|inner| is_member_path(inner) || is_call_expression(inner))
}

fn is_bracketed_placeholder(value: &str) -> bool {
    value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|inner| {
            PASSWORD_PLACEHOLDERS.contains(&inner.to_ascii_lowercase().as_str())
                || is_doc_placeholder(inner)
        })
}

fn is_shell_variable(value: &str) -> bool {
    value.strip_prefix('$').is_some_and(|name| {
        is_identifier(name)
            && (!has_digit(name)
                || name
                    .chars()
                    .all(|ch| ch == '_' || ch.is_ascii_lowercase() || ch.is_ascii_digit()))
    })
}

/// A password slot in a DSN that is code or documentation, not a credential: a format-string
/// placeholder (`{}`, `{1}`, `{cfg.password}`, `%s`, `$pass`, `{$pass}`) or a stand-in word.
pub(crate) fn is_dsn_placeholder(value: &str) -> bool {
    let lowered = value.to_ascii_lowercase();
    PASSWORD_PLACEHOLDERS.contains(&lowered.as_str())
        || is_brace_placeholder(value)
        || is_printf_verb(value)
        || is_shell_variable(value)
        || is_swift_interpolation(value)
        || is_bracketed_placeholder(value)
        || is_doc_placeholder(value)
}

fn is_short_alphanumeric_word(segment: &str) -> bool {
    segment.len() <= MAX_ALPHANUMERIC_WORD_LEN
        && segment.chars().any(|ch| ch.is_ascii_lowercase())
        && segment
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
}

fn is_acronym(segment: &str) -> bool {
    let all_upper_letters = segment.chars().all(|ch| ch.is_ascii_uppercase());
    let upper_alphanumeric = segment.starts_with(|ch: char| ch.is_ascii_uppercase())
        && segment
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit());
    (all_upper_letters && segment.len() <= MAX_ACRONYM_LEN)
        || (upper_alphanumeric && segment.len() <= MAX_ALPHANUMERIC_ACRONYM_LEN)
}

/// `Expiry`, `AuthService` or `OAuth`: capitalized words of lowercase letters, where only the
/// first word may open with a short run of capitals.
pub(crate) fn is_capitalized_words(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    let lead = bytes.iter().take_while(|b| b.is_ascii_uppercase()).count();
    if !(1..=MAX_CAPITALIZED_LEAD).contains(&lead) {
        return false;
    }
    let mut lowercase_run = 0;
    for &byte in &bytes[lead..] {
        if byte.is_ascii_lowercase() {
            lowercase_run += 1;
        } else if byte.is_ascii_uppercase() && lowercase_run >= MIN_LOWERCASE_RUN {
            lowercase_run = 0;
        } else {
            return false;
        }
    }
    lowercase_run >= MIN_LOWERCASE_RUN
}

/// `helperRegistryTestsV2` or `RegexPatternForTokens`: an optional lowercase word, then
/// capitalized words, then an optional version suffix.
pub(crate) fn is_camel_case_name(body: &str) -> bool {
    let words = body.trim_start_matches(|ch: char| ch.is_ascii_lowercase());
    let words = words
        .trim_end_matches(|ch: char| ch.is_ascii_digit())
        .trim_end_matches(|ch: char| ch.is_ascii_uppercase());
    words.is_empty() || is_capitalized_words(words)
}

/// `readApi` or `updateUserProfile`: a lowercase word followed by capitalized words.
fn is_lower_camel_word(segment: &str) -> bool {
    segment.len() <= MAX_WORD_SEGMENT_LEN
        && segment.starts_with(|ch: char| ch.is_ascii_lowercase())
        && segment.chars().any(|ch| ch.is_ascii_uppercase())
        && is_camel_case_name(segment)
}

fn starts_word(bytes: &[u8], i: usize) -> bool {
    let prev = i.checked_sub(1).map(|p| bytes[p]);
    let next = bytes.get(i + 1);
    match bytes[i] {
        b if b.is_ascii_lowercase() => !prev.is_some_and(|p| p.is_ascii_alphabetic()),
        b if b.is_ascii_uppercase() => {
            !prev.is_some_and(|p| p.is_ascii_uppercase())
                && next.is_some_and(|n| n.is_ascii_lowercase())
        }
        _ => false,
    }
}

/// A camelCase stand-in such as `yourClientSecretGoesHere` or `DummyKeyForDocsReplaceMe`: one
/// of its words is `your`, `here`, `replace`, `dummy`, `placeholder` or `example`.
pub(crate) fn is_camel_doc_placeholder(value: &str) -> bool {
    let bytes = value.as_bytes();
    (0..bytes.len())
        .filter(|&i| starts_word(bytes, i))
        .any(|i| {
            let len = 1 + bytes[i + 1..]
                .iter()
                .take_while(|b| b.is_ascii_lowercase())
                .count();
            let word = &value[i..i + len];
            CAMEL_DOC_WORDS
                .iter()
                .any(|doc| word.eq_ignore_ascii_case(doc))
        })
}

/// `My` or `IPv`: one or two capitals and a short lowercase run, only a word when a version
/// number or an acronym tail follows it (`MySQL`, `IPv6`).
fn is_short_capitalized_word(core: &str) -> bool {
    let lead = core
        .chars()
        .take_while(|ch| ch.is_ascii_uppercase())
        .count();
    let rest = &core[lead..];
    (1..=MAX_CAPITALIZED_LEAD).contains(&lead)
        && (1..=MAX_SHORT_WORD_LOWERCASE).contains(&rest.len())
        && rest.chars().all(|ch| ch.is_ascii_lowercase())
}

/// `GraphQL`, `PostgreSQL`, `MySQL`, `OAuth2`, `IPv6`, `Base64` or `KeycloakRealm2`: a
/// capitalized or camel word that ends in a short acronym run or a version number.
fn is_product_word(segment: &str) -> bool {
    let without_digits = segment.trim_end_matches(|ch: char| ch.is_ascii_digit());
    let digits = segment.len() - without_digits.len();
    let core = without_digits.trim_end_matches(|ch: char| ch.is_ascii_uppercase());
    let tail = without_digits.len() - core.len();
    let tail_fits = tail == 0 || (MIN_ACRONYM_TAIL_LEN..=MAX_ACRONYM_TAIL_LEN).contains(&tail);
    segment.len() <= MAX_WORD_SEGMENT_LEN
        && digits <= MAX_TRAILING_DIGITS
        && digits + tail > 0
        && tail_fits
        && (is_capitalized_words(core)
            || is_lower_camel_word(core)
            || is_short_capitalized_word(core))
}

/// `27T10` or `2024Q4`: digits, one capital, digits, as in ISO times and quarters.
fn is_date_part(segment: &str) -> bool {
    let Some((pos, _)) = segment
        .char_indices()
        .find(|(_, ch)| ch.is_ascii_uppercase())
    else {
        return false;
    };
    let (before, after) = (&segment[..pos], &segment[pos + 1..]);
    let is_number = |part: &str| {
        (1..=MAX_DATE_PART_DIGITS).contains(&part.len())
            && part.chars().all(|ch| ch.is_ascii_digit())
    };
    is_number(before) && is_number(after)
}

fn is_word_segment(segment: &str) -> bool {
    let all_lowercase = segment.chars().all(|ch| ch.is_ascii_lowercase());
    let all_digits = segment.chars().all(|ch| ch.is_ascii_digit());
    let version = segment
        .strip_prefix('v')
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()));
    !segment.is_empty()
        && ((all_lowercase && segment.len() <= MAX_WORD_SEGMENT_LEN)
            || all_digits
            || version
            || is_short_alphanumeric_word(segment)
            || is_acronym(segment)
            || is_lower_camel_word(segment)
            || is_product_word(segment)
            || is_date_part(segment)
            || (is_capitalized_words(segment) && segment.len() <= MAX_WORD_SEGMENT_LEN))
}

/// A kebab or snake name such as `glpat-rotation-policy`, `sk-1234-fix-login-v2` or
/// `glrt-runners-on-arm64`: every segment is a short word (`k8s`, `Expiry`, `README`), a
/// number or a version tag. No real token has this shape.
pub(crate) fn is_word_list_token(value: &str) -> bool {
    let segments: Vec<&str> = value.split(WORD_SEPARATORS).collect();
    segments.len() >= MIN_WORD_LIST_SEGMENTS && segments.iter().all(|seg| is_word_segment(seg))
}

pub(crate) fn is_port_then_path(value: &str) -> bool {
    match value.split_once(PORT_TERMINATORS) {
        Some((port, _)) => port.chars().all(|ch| ch.is_ascii_digit()),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_treat_generic_method_calls_as_calls() {
        assert!(is_function_call(
            "configService.getOrThrow<string>('JWT_SECRET')"
        ));
        assert!(is_function_call("Buffer.from<string>(raw)"));
        assert!(!is_function_call("Fake<Pass(1"));
    }

    #[test]
    fn should_recognize_erb_and_shell_templates() {
        assert!(is_template("<%="));
        assert!(is_template("${DB_PASSWORD}"));
        assert!(is_template("$DB_PASSWORD"));
        assert!(!is_template("$ecretValue1"));
    }

    #[test]
    fn should_recognize_format_and_interpolation_placeholders() {
        assert!(is_template("{password}"));
        assert!(is_template("%(password)s"));
        assert!(is_template("#{mongo_pw}"));
        assert!(is_template("$(DB_PASS)"));
        assert!(!is_template("{Fake Pass}"));
        assert!(!is_template("{}"));
    }

    #[test]
    fn should_treat_calls_interpolations_and_bracketed_words_as_dsn_placeholders() {
        for value in [
            "{quote_plus(password)}",
            "{settings.DB_PASSWORD.get_secret_value()}",
            "{urllib.parse.quote_plus(cfg.password)}",
            "{Uri.EscapeDataString(pw)}",
            "\\(password)",
            "$dbPassword",
            "[YOUR-PASSWORD]",
            "[password]",
        ] {
            assert!(is_dsn_placeholder(value), "{value}");
        }
        for value in [
            "$ecretValue1",
            "Fake{Pass}9",
            "[FakePass9]",
            "{quote_plus('Fake9')}",
        ] {
            assert!(!is_dsn_placeholder(value), "{value}");
        }
    }

    #[test]
    fn should_recognize_kebab_word_lists_but_not_tokens() {
        for value in [
            concat!("glpat-", "rotation-policy-for-ci-jobs"),
            concat!("sk-ant-", "design-tokens-migration-notes"),
            concat!("xoxb-", "1234-fix-login-flow"),
            "sk-learn-preprocessing-v2",
        ] {
            assert!(is_word_list_token(value), "{value}");
        }
        for value in [
            concat!("glpat-", "FAKEfakeFAKEfake1234"),
            concat!("sk-ant-", "api03-FAKEfakeFAKEfake1234"),
            concat!("xoxb-", "1234-FAKEFAKEfake"),
            concat!("glpat-", "abcdefghijklmnop1234"),
            concat!("GOCSPX-", "FAKEfakeFAKEfakeFAKE12"),
            concat!("xoxb-", "1234-AbCdEfGh"),
            concat!("glpat-", "Ab1cD2eF3gH4iJ5kL6mN"),
        ] {
            assert!(!is_word_list_token(value), "{value}");
        }
    }

    #[test]
    fn should_recognize_word_lists_with_alphanumeric_capitalized_and_acronym_words() {
        for value in [
            concat!("glpat-", "rotation-for-k8s-runners"),
            concat!("glpat-", "del-runner-de-staging-en-ec2"),
            concat!("glrt-", "runners-on-arm64-nodes"),
            concat!("sk-ant-", "oauth2-client-migration"),
            concat!("sk-proj-", "Q4-roadmap-for-the-admin-portal-and-billing-v2"),
            concat!("sk-proj-", "AuthService-refactor-plan-for-keycloak-v2-2024"),
            concat!("glpat-", "Expiry-Notification-Job-Runbook"),
            concat!("xoxb-", "12345-Integration-Tests-README"),
            concat!("GOCSPX-", "client-secret-goes-in-vault"),
        ] {
            assert!(is_word_list_token(value), "{value}");
        }
    }

    #[test]
    fn should_recognize_word_lists_with_product_names_and_date_segments() {
        for value in [
            concat!("glpat-", "scopes-for-GraphQL-API"),
            concat!("glpat-", "PostgreSQL-mirror"),
            concat!("sk-ant-", "DynamoDB-notes"),
            concat!("xoxb-", "2024-MySQL"),
            concat!("glpat-", "IPv6-runners"),
            concat!("glpat-", "Base64-notes"),
            concat!("glpat-", "OpenShift4-runners"),
            concat!("glpat-", "KeycloakRealm2-sync"),
            concat!("glpat-", "OAuth2-clients"),
            concat!("glpat-", "notes-2024-11-27T10"),
            concat!("sk-ant-", "runbook-2024Q4"),
            concat!("sk-proj-", "notes-final-DYNAMODB"),
        ] {
            assert!(is_word_list_token(value), "{value}");
        }
        for value in [
            concat!("glpat-", "FAKEfakeFAKEfake1234"),
            concat!("glpat-", "FAKE-fakeFAKEfake1234"),
            concat!("xoxb-", "1234-FAKEFAKEfake"),
            concat!("glpat-", "Ab1cD2eF3gH4iJ5kL6mN"),
            concat!("glpat-", "AbCdEfGhIj12"),
            concat!("glpat-", "ABCDEFGHIJKL"),
            "glpat-12Ab34",
        ] {
            assert!(!is_word_list_token(value), "{value}");
        }
    }

    #[test]
    fn should_treat_capitalized_words_but_not_random_case_as_words() {
        for value in ["Expiry", "AuthService", "OAuth", "Runbook"] {
            assert!(is_capitalized_words(value), "{value}");
        }
        for value in ["FAKEfake", "AbCdEf", "aBcDeF", "FAKEFAKEfake", "AuthS"] {
            assert!(!is_capitalized_words(value), "{value}");
        }
    }

    #[test]
    fn should_treat_a_long_fill_run_as_a_doc_placeholder() {
        assert!(is_doc_placeholder("SyXXXXXXXXXXXXXXXXXXXXXXXXX"));
        assert!(is_doc_placeholder("T00000000/B00000000/XXXXXXXXXXXX"));
        assert!(!is_doc_placeholder("FAKEfakeFAKEfake1234"));
    }
}
