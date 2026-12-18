//! Tier 2: generic credential heuristics (key/value assignments, CLI flags, prose). They only
//! flag text at the export, git-sync and cloud gates and never rewrite it at save time, so they
//! favour recall over precision.

use std::sync::LazyLock;

use super::engine::{ARN_PREFIX, Candidate, Rule, SecretKind, Tier, Validator, always};
use super::tier1::{
    AWS_ACCESS_KEY_PATTERN, PEM_BASE64, PEM_HEADER, PEM_NEWLINE, is_aws_key_shape, is_pem_key_block,
};
use super::values::{
    has_digit, has_letter_and_strong_shape, has_mixed_case, is_doc_placeholder, is_dsn_placeholder,
    is_function_call, is_identifier, is_lowercase_word_list, is_member_access, is_placeholder,
    is_port_then_path,
};

const MIN_NUMERIC_PASSWORD_LEN: usize = 6;
const NON_SECRET_VALUES: &[&str] = &["bearer", "basic", "digest", "function"];
const METADATA_KEY_SUFFIXES: &[&str] = &[
    "_type",
    "_budget",
    "_count",
    "_limit",
    "_rate",
    "_expires",
    "_expires_in",
    "_expiry",
    "_ttl",
    "_url",
    "_uri",
    "_name",
    "_length",
    "_size",
    "_endpoint",
    "_policy",
    "_mode",
    "_arn",
    "_id",
    "_algorithm",
    "_timeout",
    "_issuer",
    "_audience",
    "_store",
    "_backend",
    "_provider",
    "_header",
    "_hasher",
    "_hash",
    "_hashing",
    "_strategy",
    "_ref",
    "_regex",
    "_pattern",
    "_format",
    "_field",
    "_service",
    "_prefix",
    "_lifetime",
];
const NON_SECRET_ATTRIBUTE_WORDS: &[&str] = &[
    "issuer",
    "audience",
    "store",
    "backend",
    "provider",
    "header",
    "hasher",
    "strategy",
    "service",
    "manager",
    "factory",
    "client",
    "handler",
    "guard",
    "module",
    "repository",
    "credentials",
    "config",
    "options",
];
const NON_SECRET_KEY_NAMES: &[&str] = &[
    "sort_key",
    "partition_key",
    "primary_key",
    "foreign_key",
    "cache_key",
    "idempotency_key",
    "public_key",
    "routing_key",
    "shard_key",
    "hash_key",
    "range_key",
    "i18n_key",
    "translation_key",
    "lookup_key",
    "map_key",
    "dict_key",
    "object_key",
    "group_key",
    "dedup_key",
    "dedupe_key",
    "unique_key",
    "composite_key",
    "row_key",
    "index_key",
    "search_key",
    "lock_key",
];
const SELF_REFERENCE_PREFIXES: &[char] = &['$', '@', ':', '&', '*'];
const KEY_SEGMENT_SEPARATORS: &[char] = &['.', '-'];
const KEY_WORD_SEPARATORS: &[char] = &['.', '-', '_'];
const PORT_PROTOCOL_SUFFIXES: &[&str] = &["/tcp", "/udp", "/sctp"];
const MIN_PORT_MAPPING_PARTS: usize = 3;
const GITHUB_PERMISSION_KEY: &str = "id_token";
const GITHUB_PERMISSION_LEVELS: &[&str] = &["read", "write", "none"];
const GENERIC_TYPE_KEYWORDS: &[&str] = &["typeof", "keyof", "readonly", "infer"];
const MIN_AWS_SECRET_CASE_CHARS: usize = 4;
const PASSWORD_KEY_MARKERS: &[&str] = &["pass", "pwd", "pin"];
const PATH_KEYS: &[&str] = &["pwd", "cwd", "dir", "path", "home"];
const PATH_KEY_SUFFIXES: &[&str] = &["_dir", "_path", "_file", "_home", "_folder"];
const MIN_PATH_SEGMENTS: usize = 2;
const MIN_WEAK_KEY_VALUE_LEN: usize = 8;
const MIN_UNVALIDATED_BEARER_LEN: usize = 16;
const MIN_CAPABILITY_SEGMENT_LEN: usize = 16;
const MIN_PHRASE_WORDS: usize = 2;
const MIN_PASSPHRASE_WORDS: usize = 3;
const MAX_PASSPHRASE_WORDS: usize = 24;
const URL_SCHEME_SEPARATOR: &str = "://";
const PROSE_WORDS: &[&str] = &[
    "a", "after", "an", "and", "are", "as", "at", "be", "been", "before", "by", "can", "could",
    "each", "every", "for", "from", "if", "in", "is", "it", "must", "no", "not", "of", "on",
    "only", "or", "per", "see", "should", "stored", "that", "the", "this", "to", "used", "uses",
    "using", "via", "was", "when", "will", "with",
];
const STATUS_WORDS: &[&str] = &[
    "updated",
    "rotated",
    "changed",
    "reset",
    "removed",
    "required",
    "missing",
    "expired",
    "revoked",
    "hidden",
    "masked",
    "set",
    "unset",
    "empty",
    "configured",
    "stored",
    "invalid",
];
const TYPE_NAMES: &[&str] = &[
    "string",
    "str",
    "String",
    "number",
    "int",
    "integer",
    "float",
    "bool",
    "boolean",
    "any",
    "unknown",
    "bytes",
    "Buffer",
    "Uint8Array",
    "object",
    "Object",
    "Optional",
    "Option",
    "Record",
    "Array",
    "List",
    "Dict",
    "Map",
    "Vec",
    "SecretStr",
    "SecretString",
];
const CODE_KEYWORDS: &[&str] = &[
    "await", "new", "async", "yield", "typeof", "return", "require", "import", "lambda",
];
const CODE_REFERENCE_PREFIXES: &[&str] = &[
    "$(",
    "`",
    "os.environ",
    "os.getenv",
    "process.env",
    "import.meta.env",
    "std::env",
    "env::var",
    "system.getenv",
    "this.",
    "self.",
];

pub(crate) static RULES: LazyLock<Vec<Rule>> = LazyLock::new(rules);

fn normalized_key(key: &str) -> String {
    key.to_ascii_lowercase().replace(['-', '.'], "_")
}

fn is_metadata_key(key: &str) -> bool {
    let key = normalized_key(key);
    METADATA_KEY_SUFFIXES.iter().any(|s| key.ends_with(s))
}

fn is_non_secret_key_name(key: &str) -> bool {
    let key = format!("_{}_", normalized_key(key));
    NON_SECRET_KEY_NAMES
        .iter()
        .any(|name| key.contains(&format!("_{name}_")))
}

fn is_password_key(key: &str) -> bool {
    let key = normalized_key(key);
    PASSWORD_KEY_MARKERS.iter().any(|m| key.contains(m))
}

fn is_path_key(key: &str) -> bool {
    let key = normalized_key(key);
    PATH_KEYS.contains(&key.as_str()) || PATH_KEY_SUFFIXES.iter().any(|s| key.ends_with(s))
}

fn has_path_prefix(value: &str) -> bool {
    value.starts_with(['/', '~']) || value.starts_with("./") || value.starts_with("../")
}

fn has_path_shape(value: &str) -> bool {
    let segments = value.split('/').filter(|seg| !seg.is_empty()).count();
    segments >= MIN_PATH_SEGMENTS && !has_digit(value) && !has_mixed_case(value)
}

fn is_path_like(value: &str, key: Option<&str>) -> bool {
    has_path_prefix(value) && (key.is_some_and(is_path_key) || has_path_shape(value))
}

fn is_subscript(value: &str) -> bool {
    let Some((target, _)) = value.split_once('[') else {
        return false;
    };
    !target.is_empty() && target.split('.').all(is_identifier)
}

fn is_self_reference(value: &str, key: &str) -> bool {
    let name = value.trim_start_matches(SELF_REFERENCE_PREFIXES);
    if name.is_empty() {
        return false;
    }
    let last_segment = key.rsplit(KEY_SEGMENT_SEPARATORS).next().unwrap_or(key);
    let mut words: Vec<&str> = key.split(KEY_WORD_SEPARATORS).collect();
    words.pop();
    name.eq_ignore_ascii_case(key)
        || name.eq_ignore_ascii_case(last_segment)
        || words.iter().any(|w| name.eq_ignore_ascii_case(w))
}

fn last_camel_word(value: &str) -> Option<&str> {
    let start = value
        .char_indices()
        .skip(1)
        .filter(|(_, ch)| ch.is_ascii_uppercase())
        .map(|(i, _)| i)
        .last()?;
    let word = &value[start..];
    (word.len() > 2 && word.chars().all(|ch| ch.is_ascii_alphabetic())).then_some(word)
}

fn without_unbalanced_parens(value: &str) -> &str {
    if value.contains('(') {
        value
    } else {
        value.trim_end_matches(')')
    }
}

fn is_identifier_reference(value: &str, key: &str) -> bool {
    let value = without_unbalanced_parens(value);
    if !value.starts_with(|ch: char| ch.is_ascii_alphabetic())
        || !value.chars().all(|ch| ch.is_ascii_alphanumeric())
    {
        return false;
    }
    let Some(word) = last_camel_word(value) else {
        return false;
    };
    let word = word.to_ascii_lowercase();
    if NON_SECRET_ATTRIBUTE_WORDS.contains(&word.as_str()) {
        return true;
    }
    value.starts_with(|ch: char| ch.is_ascii_lowercase()) && normalized_key(key).contains(&word)
}

fn is_credential_segment(segment: &str) -> bool {
    segment.len() >= MIN_CREDENTIAL_SEGMENT_LEN
        && has_digit(segment)
        && segment.chars().any(|ch| ch.is_ascii_alphabetic())
}

fn is_inner_number(segment: &str) -> bool {
    segment.len() >= MIN_INNER_NUMBER_LEN && segment.chars().all(|ch| ch.is_ascii_digit())
}

/// A resource name that repeats the key, such as `DB_PASSWORD=db-password` or
/// `secret: my-k8s-secret-name`. A long letters-and-digits run (`key-3ax6xnjp…`) or a number
/// in the middle (`password-2024-prod`) makes it a credential instead.
fn is_named_reference(value: &str, key: &str) -> bool {
    let key = normalized_key(key);
    let last_segment = key.rsplit('_').next().unwrap_or(&key);
    let segments: Vec<&str> = value.split(['-', '_']).collect();
    let Some((_, inner)) = segments.split_last() else {
        return false;
    };
    segments.len() > 1
        && segments.iter().all(|seg| {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        })
        && segments.contains(&last_segment)
        && !segments.iter().any(|seg| is_credential_segment(seg))
        && !inner.iter().any(|seg| is_inner_number(seg))
}

fn has_capability_segment(rest: &str) -> bool {
    rest.split(['/', '?', '&', '=', '#']).any(|seg| {
        seg.len() >= MIN_CAPABILITY_SEGMENT_LEN
            && has_digit(seg)
            && seg.chars().any(|ch| ch.is_ascii_alphabetic())
    })
}

fn is_plain_url(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once(URL_SCHEME_SEPARATOR) else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    is_identifier(&scheme.replace(['+', '.', '-'], "_"))
        && authority_end > 0
        && !rest[..authority_end].contains('@')
        && !has_capability_segment(&rest[authority_end..])
}

fn is_ratio(value: &str) -> bool {
    value.split_once('/').is_some_and(|(left, right)| {
        [left, right]
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
    })
}

fn is_unquoted_reference(c: &Candidate) -> bool {
    if c.member_declaration || is_plain_url(c.value) || is_ratio(c.value) {
        return true;
    }
    c.key.is_some_and(|key| {
        is_identifier_reference(c.value, key) || is_named_reference(c.value, key)
    })
}

fn is_port_mapping(value: &str) -> bool {
    let spec = PORT_PROTOCOL_SUFFIXES
        .iter()
        .find_map(|suffix| value.strip_suffix(suffix))
        .unwrap_or(value);
    let parts: Vec<&str> = spec.split(':').collect();
    let is_port =
        |part: &&str| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit() || ch == '-');
    parts.len() >= MIN_PORT_MAPPING_PARTS && parts[1..].iter().all(is_port)
}

fn is_code_like(value: &str) -> bool {
    let lowered = value.to_ascii_lowercase();
    NON_SECRET_VALUES.contains(&lowered.as_str())
        || CODE_KEYWORDS.contains(&lowered.as_str())
        || lowered.starts_with("function(")
        || lowered.starts_with("function ")
        || CODE_REFERENCE_PREFIXES
            .iter()
            .any(|p| lowered.starts_with(p))
        || is_function_call(value)
        || is_member_access(value)
        || is_subscript(value)
}

fn is_numeric_secret(value: &str, key: Option<&str>) -> Option<bool> {
    let digits = value.strip_suffix('%').unwrap_or(value);
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        return None;
    }
    if digits.len() != value.len() {
        return Some(false);
    }
    Some(key.is_some_and(is_password_key) && digits.len() >= MIN_NUMERIC_PASSWORD_LEN)
}

fn is_type_annotation(value: &str) -> bool {
    let name_end = value
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or(value.len());
    let (name, rest) = value.split_at(name_end);
    TYPE_NAMES.contains(&name) && (rest.is_empty() || rest.starts_with(['[', '<', '|', '?']))
        || is_generic_type(value)
}

fn is_type_argument(inner: &str) -> bool {
    inner.chars().all(|ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ',' | '|' | '<' | '>' | '[' | ']')
    })
}

fn is_generic_type(value: &str) -> bool {
    let Some((name, inner)) = value.split_once('<') else {
        return false;
    };
    if !name.starts_with(|ch: char| ch.is_ascii_uppercase()) || !is_identifier(name) {
        return false;
    }
    match inner.strip_suffix('>') {
        Some(args) => !args.is_empty() && is_type_argument(args),
        None => GENERIC_TYPE_KEYWORDS.contains(&inner),
    }
}

fn is_assignment_secret(c: &Candidate) -> bool {
    if c.inside_template || is_placeholder(c.value) || is_path_like(c.value, c.key) {
        return false;
    }
    if c.value.starts_with(ARN_PREFIX) {
        return false;
    }
    if !c.quoted && is_type_annotation(c.value) {
        return false;
    }
    if !c.quoted && is_code_like(c.value) {
        return false;
    }
    if c.key.is_some_and(is_metadata_key) {
        return false;
    }
    if c.key.is_some_and(|key| is_self_reference(c.value, key)) {
        return false;
    }
    if !c.quoted && is_unquoted_reference(c) {
        return false;
    }
    is_numeric_secret(c.value, c.key).unwrap_or(true)
}

fn is_identifier_key(key: &str) -> bool {
    key.contains('_') || key.chars().skip(1).any(|ch| ch.is_ascii_uppercase())
}

fn has_strong_value(c: &Candidate) -> bool {
    c.quoted || has_digit(c.value) || has_mixed_case(c.value)
}

fn is_prose_or_status_word(value: &str) -> bool {
    let lowered = value.to_ascii_lowercase();
    PROSE_WORDS.contains(&lowered.as_str()) || STATUS_WORDS.contains(&lowered.as_str())
}

fn is_github_permission(c: &Candidate) -> bool {
    c.key
        .is_some_and(|key| normalized_key(key) == GITHUB_PERMISSION_KEY)
        && GITHUB_PERMISSION_LEVELS.contains(&c.value)
}

fn is_colon_secret(c: &Candidate) -> bool {
    if !is_assignment_secret(c) || is_github_permission(c) {
        return false;
    }
    has_strong_value(c)
        || c.standalone_line
        || c.key.is_some_and(is_identifier_key)
        || (c.key.is_some_and(is_password_key) && !is_prose_or_status_word(c.value))
}

fn is_flag_secret(c: &Candidate) -> bool {
    !c.value.starts_with('-') && is_assignment_secret(c) && has_strong_value(c)
}

fn is_bearer_credential(c: &Candidate) -> bool {
    (c.value.len() >= MIN_UNVALIDATED_BEARER_LEN || has_digit(c.value)) && is_authorization_value(c)
}

fn is_encoded_credential(c: &Candidate) -> bool {
    has_digit(c.value) || has_mixed_case(c.value) || c.value.ends_with('=')
}

fn is_weak_key_secret(c: &Candidate) -> bool {
    !c.key.is_some_and(is_non_secret_key_name)
        && c.value.len() >= MIN_WEAK_KEY_VALUE_LEN
        && is_assignment_secret(c)
        && has_letter_and_strong_shape(c.value)
}

fn is_phrase_secret(c: &Candidate) -> bool {
    c.value.split_whitespace().count() >= MIN_PHRASE_WORDS && is_assignment_secret(c)
}

fn is_word_passphrase(c: &Candidate) -> bool {
    let words: Vec<&str> = c.value.split_whitespace().collect();
    c.standalone_line
        && (MIN_PASSPHRASE_WORDS..=MAX_PASSPHRASE_WORDS).contains(&words.len())
        && words
            .iter()
            .all(|w| w.chars().all(|ch| ch.is_ascii_lowercase()) && !PROSE_WORDS.contains(w))
        && is_assignment_secret(c)
}

fn is_attached_password_flag(c: &Candidate) -> bool {
    has_letter_and_strong_shape(c.value) && !is_code_like(c.value) && !is_port_mapping(c.value)
}

fn is_login_password_flag(c: &Candidate) -> bool {
    c.value.chars().any(|ch| ch.is_ascii_alphabetic())
        && !c.value.starts_with('-')
        && !is_placeholder(c.value)
        && !is_code_like(c.value)
        && !is_port_mapping(c.value)
}

fn is_not_placeholder(c: &Candidate) -> bool {
    !is_placeholder(c.value)
}

fn is_upper_snake_name(value: &str) -> bool {
    value.contains('_')
        && value.starts_with(|ch: char| ch.is_ascii_uppercase())
        && value
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_uppercase() || ch.is_ascii_digit())
}

fn is_camel_case_variable(value: &str) -> bool {
    is_identifier(value) && !has_digit(value) && has_mixed_case(value)
}

fn is_authorization_value(c: &Candidate) -> bool {
    !is_placeholder(c.value)
        && !is_code_like(c.value)
        && !is_doc_placeholder(c.value)
        && !is_lowercase_word_list(c.value)
        && !is_upper_snake_name(c.value)
        && !is_camel_case_variable(c.value)
        && !c.following.starts_with('(')
}

fn is_prose_password(c: &Candidate) -> bool {
    has_digit(c.value)
        && c.value.chars().any(|ch| ch.is_ascii_alphabetic())
        && !is_placeholder(c.value)
        && !is_code_like(c.value)
}

fn is_shaped_password(c: &Candidate) -> bool {
    has_digit(c.value)
        && has_mixed_case(c.value)
        && !is_placeholder(c.value)
        && !is_code_like(c.value)
        && !is_port_mapping(c.value)
        && !is_path_like(c.value, None)
}

fn is_strong_credential(c: &Candidate) -> bool {
    has_letter_and_strong_shape(c.value)
}

fn is_table_secret(c: &Candidate) -> bool {
    !c.value.contains(char::is_whitespace)
        && has_letter_and_strong_shape(c.value)
        && !is_type_annotation(c.value)
        && is_assignment_secret(c)
}

fn is_prose_secret(c: &Candidate) -> bool {
    let has_symbol = c
        .value
        .chars()
        .any(|ch| !(ch.is_ascii_alphanumeric() || ch == '_'));
    (has_digit(c.value) || has_symbol)
        && !is_placeholder(c.value)
        && !is_type_annotation(c.value)
        && !is_code_like(c.value)
        && !is_path_like(c.value, None)
}

fn is_aws_secret_shape(c: &Candidate) -> bool {
    let count = |pred: fn(&char) -> bool| c.value.chars().filter(pred).count();
    count(char::is_ascii_uppercase) >= MIN_AWS_SECRET_CASE_CHARS
        && count(char::is_ascii_lowercase) >= MIN_AWS_SECRET_CASE_CHARS
        && has_digit(c.value)
        && !c.value.starts_with('/')
        && !c.value.ends_with('/')
        && !c.value.contains("//")
}

const SECRET_KEY: &str = r"(?P<key>_*(?:[a-z0-9]+[_.-])*(?:[a-z0-9]*p[a4][s5]{2}(?:w[o0]rd|wd)|[a-z0-9]*pass(?:word|wd|phrase|key)|(?-i:[A-Z0-9]*(?:PASS|PWD))|(?-i:[A-Z0-9]*(?:TOKEN|SECRET|SECRETKEY|APIKEY))|authtoken|secretkey|apitoken|accesstoken|pass|pwd|secret|token|mnemonic|seed[_-]?phrase|api[_-]?key|apikey|access[_-]?key|private[_-]?key|(?-i:[a-z][a-zA-Z0-9]*(?:Secret|Token|Password|Passwd|Passphrase|Pass|Pwd|ApiKey|AccessKey|PrivateKey|SecretKey)))(?:[_.-][a-z0-9]+)*)";
const KEY_QUOTE: &str = r#"(?:\\?["'])?\]?(?:\*\*|__)?"#;
const QUOTED_VALUE: &str = r#"\\"(?P<secret_edq>(?:[^"\\\n]|\\[^"\n])+)\\"|"(?P<secret_dq>(?:[^"\\\n]|\\[^\n])+)"|\\'(?P<secret_esq>[^'\\\n]+)\\'|'(?P<secret_sq>(?:[^'\\\n]|\\[^\n])+)'"#;
const BACKTICK_VALUE: &str = r"`(?P<secret_bt>[^`\n]+)`";
const BARE_VALUE: &str = r#"(?P<secret>[^\s"',;&]{2,}(?:[,;][^\s"',;&]+)*)"#;
const ASSIGN_OP: &str = r"(?:=>|:=|=)";
const PHRASE_KEY: &str = r"(?P<key>_*(?:[a-z0-9]+[_.-])*(?:mnemonic|seed[_-]?phrase|pass[_-]?phrase|recovery[_-]?phrase)(?:[_.-][a-z0-9]+)*)";
const WEAK_SECRET_KEY: &str =
    r"(?P<key>_*(?:[a-z0-9]+[_.-])*(?:credentials?|auth|[a-z0-9]+_key)(?:[_.-][a-z0-9]+)*)";
const FLAG_KEY: &str =
    r"(?P<key>(?:[a-z0-9]+-)*(?:password|passwd|pass|pwd|authtoken|token|secret|api-?key))";

fn assignment_specs() -> Vec<(SecretKind, String, Validator)> {
    let assignment_eq =
        format!(r#"(?i)\b{SECRET_KEY}{KEY_QUOTE}\s*{ASSIGN_OP}\s*(?:{QUOTED_VALUE}|{BARE_VALUE})"#);
    let assignment_colon = format!(
        r#"(?i)\b{SECRET_KEY}{KEY_QUOTE}\s*:(?:\*\*|__)?\s*(?:{QUOTED_VALUE}|{BACKTICK_VALUE}|{BARE_VALUE})"#
    );
    let flag = format!(r#"(?i)(?:^|\s)--?{FLAG_KEY}\s+(?:{QUOTED_VALUE}|{BARE_VALUE})"#);
    let phrase = format!(
        r#"(?im)\b{PHRASE_KEY}{KEY_QUOTE}[ \t]*[=:][ \t]*(?P<secret>[^\s"'][^\r\n"']*?)[ \t]*$"#
    );
    let passphrase = format!(
        r#"(?im)\b{SECRET_KEY}{KEY_QUOTE}[ \t]*[=:][ \t]*(?P<secret>[a-z]+(?:[ \t]+[a-z]+){{2,}})[ \t]*$"#
    );
    let weak_assignment = format!(
        r#"(?i)\b{WEAK_SECRET_KEY}{KEY_QUOTE}\s*(?:{ASSIGN_OP}|:)\s*(?:{QUOTED_VALUE}|{BARE_VALUE})"#
    );
    let authtoken_command =
        format!(r#"(?i)(?:^|\s)(?P<key>(?:add-)?authtoken)[ \t]+(?:{QUOTED_VALUE}|{BARE_VALUE})"#);
    let xml_element = format!(r#"(?i)<{SECRET_KEY}>(?P<secret_xml>[^<\s][^<]*)</"#);
    let app_setting =
        format!(r#"(?i)\bkey\s*=\s*"{SECRET_KEY}"\s+value\s*=\s*"(?P<secret_dq>[^"]+)""#);
    let yaml_block = format!(
        r#"(?im)\b{SECRET_KEY}{KEY_QUOTE}[ \t]*:[ \t]*[|>][-+]?[0-9]?[ \t]*\r?\n[ \t]+(?P<secret_block>\S[^\r\n]*)"#
    );
    let env_pair = format!(
        r#"(?i)\bname:[ \t]*{KEY_QUOTE}{SECRET_KEY}{KEY_QUOTE}[ \t]*\r?\n[ \t]*value:[ \t]*(?:{QUOTED_VALUE}|{BARE_VALUE})"#
    );
    let table_row = format!(
        r#"(?im)^[ \t]*\|[ \t]*(?:\*\*|`)?{SECRET_KEY}(?:\*\*|`)?[ \t]*\|[ \t]*`?(?P<secret_table>[^|`\s][^|`]*?)`?[ \t]*\|"#
    );
    vec![
        (SecretKind::Assignment, phrase, is_phrase_secret),
        (SecretKind::Assignment, passphrase, is_word_passphrase),
        (SecretKind::Assignment, assignment_eq, is_assignment_secret),
        (SecretKind::Assignment, assignment_colon, is_colon_secret),
        (SecretKind::Assignment, flag, is_flag_secret),
        (SecretKind::Assignment, weak_assignment, is_weak_key_secret),
        (SecretKind::Assignment, yaml_block, is_assignment_secret),
        (SecretKind::Assignment, env_pair, is_assignment_secret),
        (SecretKind::Assignment, authtoken_command, is_flag_secret),
        (SecretKind::Assignment, xml_element, is_assignment_secret),
        (SecretKind::Assignment, app_setting, is_assignment_secret),
        (SecretKind::Assignment, table_row, is_table_secret),
    ]
}

fn command_specs() -> Vec<(SecretKind, String, Validator)> {
    let sshpass =
        format!(r#"(?:^|\s)sshpass\s+-p\s*(?:{QUOTED_VALUE}|(?P<secret_sshpass>[^\s"']+))"#);
    let redis =
        format!(r#"\bredis-cli\b[^\n]*?\s-a\s+(?:{QUOTED_VALUE}|(?P<secret_redis>[^\s"']+))"#);
    let attached_password =
        format!(r#"(?:^|\s)-p(?:{QUOTED_VALUE}|(?P<secret>[^\s"'-][^\s"']{{5,}}))"#);
    let login_password = format!(
        r#"(?m)\blogin\b[^\n]*?\s(?:-u|--username)[ \t]+\S+[^\n]*?\s-p[ \t]+(?:{QUOTED_VALUE}|(?P<secret>[^\s"']{{6,}}))"#
    );
    let user_password = format!(
        r#"(?m)(?:^|\s)(?:-u|--user(?:name)?)\b[^\n]*?\s-p[ \t]+(?:{QUOTED_VALUE}|(?P<secret>[^\s"']{{6,}}))"#
    );
    vec![
        (
            SecretKind::Assignment,
            r"(?i)\b(?:machine[ \t\r\n]+\S+|default)[ \t\r\n]+login[ \t\r\n]+\S+[ \t\r\n]+password[ \t]+(?P<secret_netrc>\S+)"
                .into(),
            is_not_placeholder,
        ),
        (
            SecretKind::Assignment,
            r#"(?i)\b(?P<key>client[_-]?secret)[ \t]+(?P<secret>[^\s"'=:]{8,})"#.into(),
            is_flag_secret,
        ),
        (SecretKind::Assignment, login_password, is_login_password_flag),
        (SecretKind::Assignment, user_password, is_attached_password_flag),
        (SecretKind::Assignment, sshpass, is_not_placeholder),
        (SecretKind::Assignment, redis, is_not_placeholder),
        (SecretKind::Assignment, attached_password, is_attached_password_flag),
    ]
}

const SPANISH_SECRET_KEY: &str =
    r"(?P<key>contraseña|contrasena|clave(?:[ \t]+secreta|_acceso)?|secreto)";
const PROSE_SECRET_KEY: &str = r"(?P<key>pass(?:word|wd)|pwd|client[ \t_-]?secret|secret|api[ \t_-]?key|token|contraseña|contrasena|clave(?:[ \t]+secreta|_acceso)?|secreto)";
const PROSE_QUALIFIER: &str =
    r"(?:[ \t]+(?:for|de|del|de[ \t]+la|para|en|on|of)(?:[ \t]+[\w.-]+){1,3})";
const PROSE_PARENTHETICAL: &str = r"(?:[ \t]*\([^)\n]{1,40}\))";
const PROSE_VALUE: &str = r#"`?(?P<secret>[^\s`'"]{6,}?)`?(?:[\s.,;'"]|$)"#;

fn spanish_prose_specs() -> Vec<(SecretKind, String, Validator)> {
    let spanish = format!(
        r#"(?i)\b{SPANISH_SECRET_KEY}{PROSE_QUALIFIER}?{PROSE_PARENTHETICAL}?(?:[ \t]*[:=][ \t]*|[ \t]+-[ \t]+|[ \t]+(?:es|era|is)[ \t]+){PROSE_VALUE}"#
    );
    let qualified = format!(
        r#"(?i)\b{PROSE_SECRET_KEY}(?:{PROSE_QUALIFIER}{PROSE_PARENTHETICAL}?|{PROSE_PARENTHETICAL})[ \t]*[:=-][ \t]*{PROSE_VALUE}"#
    );
    let stated = format!(
        r#"(?i)\b{PROSE_SECRET_KEY}{PROSE_QUALIFIER}?(?:[ \t]+-|[ \t]+(?:is|was|es|era))[ \t]+{PROSE_VALUE}"#
    );
    vec![
        (SecretKind::Assignment, spanish, is_prose_secret),
        (SecretKind::Assignment, qualified, is_prose_secret),
        (SecretKind::Assignment, stated, is_prose_secret),
        (
            SecretKind::Assignment,
            r"(?i)\b(?P<key>(?:[a-z0-9]+_)*(?:password|passwd|pass|pwd)|contraseña|contrasena)[ \t]+(?P<secret>[^\s`'\x22]{6,})".into(),
            is_shaped_password,
        ),
        (
            SecretKind::Assignment,
            r"(?i)\blog[ \t]*in[ \t]+(?:with|as|con|como)[ \t]+\S+[ \t]*/[ \t]*(?P<secret>[^\s`'\x22]{6,})".into(),
            is_shaped_password,
        ),
        (
            SecretKind::Assignment,
            r"(?i)\b(?:credentials?|credenciales|creds)[ \t]*:?[ \t]+[^\s:/@]+:(?P<secret>[^\s@/`'\x22]{6,})".into(),
            is_shaped_password,
        ),
    ]
}

fn prose_specs() -> Vec<(SecretKind, String, Validator)> {
    vec![
        (
            SecretKind::Assignment,
            r#"(?i)\b(?P<key>pass(?:word|wd|phrase)?|secret|token|api[ _-]?key)\s+(?:is|was|=)\s+(?:set\s+to\s+)?(?:`(?P<secret_bt>[^`\s]{4,})`|"(?P<secret_dq>[^"\s]{4,})"|'(?P<secret_sq>[^'\s]{4,})')"#
                .into(),
            is_prose_secret,
        ),
        (
            SecretKind::Assignment,
            r"(?i)\b(?P<key>pass(?:word|wd)?|pwd)\s+(?:for\s+\S+\s+)?(?:is|was)\s+(?:set\s+to\s+)?(?P<secret_prose>[A-Za-z0-9!@#$%^&*_+=-]{6,})"
                .into(),
            is_prose_password,
        ),
    ]
}

fn header_specs() -> Vec<(SecretKind, String, Validator)> {
    vec![
        (
            SecretKind::BearerToken,
            r#"(?i)\bauthorization["']?\s*:\s*["']?bearer\s+(?P<secret_auth>[A-Za-z0-9._~+/-]{8,}=*)"#
                .into(),
            is_authorization_value,
        ),
        (
            SecretKind::BearerToken,
            r"(?i)\bbearer\s+(?P<secret>[A-Za-z0-9._~+/-]{8,}=*)".into(),
            is_bearer_credential,
        ),
        (
            SecretKind::BearerToken,
            r#"(?i)\bauthorization["']?\s*:\s*["']?token\s+(?P<secret>[A-Za-z0-9._~+/-]{8,}=*)"#
                .into(),
            is_encoded_credential,
        ),
        (
            SecretKind::BasicAuth,
            r"(?i)\bbasic\s+(?P<secret>[A-Za-z0-9+/]{12,}={0,2})".into(),
            is_encoded_credential,
        ),
        (
            SecretKind::BasicAuth,
            r#"(?:^|\s)(?:-u|--user)[\s=]+[^\s:"']+:(?P<secret>[^\s"']+)"#.into(),
            is_attached_password_flag,
        ),
        (
            SecretKind::AzureKey,
            r"(?i)\b(?:AccountKey|SharedAccessKey|sig)=(?P<secret>[A-Za-z0-9%+/]{16,}={0,2})".into(),
            is_encoded_credential,
        ),
        (
            SecretKind::Cookie,
            r#"(?i)\b(?:set-)?cookie["']?\s*:\s*["']?[A-Za-z0-9_.-]+=(?P<secret>[^\s;"']{8,})"#
                .into(),
            is_strong_credential,
        ),
    ]
}

const MIN_STATED_KEY_HEX_LEN: usize = 32;
const MIN_CREDENTIAL_SEGMENT_LEN: usize = 8;
const MIN_INNER_NUMBER_LEN: usize = 4;
const USERINFO_DELIMITERS: &[char] = &['?', '#'];
const IMAGE_DIGEST_PREFIXES: &[&str] = &["@sha256:", "@sha384:", "@sha512:"];
const CONNECTION_STRING: &str = r#"[a-zA-Z][a-zA-Z0-9+.-]*://[^\s:/@"'<>\[\]]*:(?P<secret>[^\s"'<>]+?)@[^\s/@?#]*(?:[/?#\s]|$)"#;

fn is_connection_secret(c: &Candidate) -> bool {
    !is_placeholder(c.value)
        && !is_dsn_placeholder(c.value)
        && !is_port_then_path(c.value)
        && !c.value.contains(USERINFO_DELIMITERS)
        && !IMAGE_DIGEST_PREFIXES
            .iter()
            .any(|prefix| c.following.starts_with(prefix))
}

fn is_not_doc_placeholder(c: &Candidate) -> bool {
    !is_doc_placeholder(c.value)
}

fn is_mixed_token(c: &Candidate) -> bool {
    has_digit(c.value) && has_mixed_case(c.value)
}

fn structural_specs() -> Vec<(SecretKind, String, Validator)> {
    let truncated_pem = format!(
        r"{PEM_HEADER}[ \t]*{PEM_NEWLINE}(?:[ \t]*{PEM_NEWLINE})?[ \t]*{PEM_BASE64}{{16,}}(?:[ \t]*{PEM_NEWLINE}[ \t]*{PEM_BASE64}+)*"
    );
    vec![
        (
            SecretKind::ConnectionString,
            CONNECTION_STRING.into(),
            is_connection_secret,
        ),
        (SecretKind::PrivateKey, truncated_pem, is_pem_key_block),
        (
            SecretKind::StripeKey,
            r"\b[sr]k_test_[A-Za-z0-9]{16,}".into(),
            is_not_doc_placeholder,
        ),
        (
            SecretKind::ApiKey,
            r"\b(?P<secret>key-[0-9a-z]{32})\b".into(),
            has_letters_and_digits,
        ),
        (
            SecretKind::ApiKey,
            r"\b(?P<secret>sk-[A-Za-z0-9]{32,})(?:[^A-Za-z0-9_-]|$)".into(),
            is_mixed_token,
        ),
    ]
}

fn is_hex_key(value: &str) -> bool {
    value.len() >= MIN_STATED_KEY_HEX_LEN
        && has_digit(value)
        && value.chars().any(|ch| ch.is_ascii_alphabetic())
        && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn is_stated_key(c: &Candidate) -> bool {
    let high_entropy = (has_digit(c.value) && has_mixed_case(c.value)) || is_hex_key(c.value);
    high_entropy
        && !is_placeholder(c.value)
        && !is_code_like(c.value)
        && !is_path_like(c.value, None)
        && !is_plain_url(c.value)
}

fn has_letters_and_digits(c: &Candidate) -> bool {
    has_digit(c.value) && c.value.chars().any(|ch| ch.is_ascii_alphabetic())
}

fn provider_key_specs() -> Vec<(SecretKind, String, Validator)> {
    vec![
        (
            SecretKind::ApiKey,
            r"\b(?P<secret>sk-[a-f0-9]{32,})(?:[^A-Za-z0-9_-]|$)".into(),
            has_letters_and_digits,
        ),
        (
            SecretKind::ApiKey,
            r#"(?i)\bkey(?:[ \t]+(?:de|del|for|of|para)[ \t]+[\w.-]+)?(?:[ \t]*[:=][ \t]*|[ \t]+(?:is|was|es|era)[ \t]+)[`"']?(?P<secret>[A-Za-z0-9_./+=-]{16,})"#
                .into(),
            is_stated_key,
        ),
    ]
}

fn is_all_letter_aws_key(c: &Candidate) -> bool {
    is_aws_key_shape(c) && !has_digit(c.value)
}

fn shape_specs() -> Vec<(SecretKind, String, Validator)> {
    vec![
        (
            SecretKind::AwsAccessKey,
            AWS_ACCESS_KEY_PATTERN.into(),
            is_all_letter_aws_key,
        ),
        (
            SecretKind::AwsSecretKey,
            r"(?i)\b(?P<key>aws_secret_access_key|aws_session_token)[ \t]+(?P<secret>[A-Za-z0-9/+=]{16,})"
                .into(),
            is_strong_credential,
        ),
        (
            SecretKind::PrivateKey,
            r"(?i)\b(?:private[\s_-]?key|privkey|pk)\b[^0-9a-z\n]{0,20}(?P<secret>0x[0-9a-f]{64})\b"
                .into(),
            always,
        ),
        (
            SecretKind::AwsSecretKey,
            r"(?:^|[^A-Za-z0-9/+=])(?P<secret>[A-Za-z0-9/+]{40})(?:[^A-Za-z0-9/+=]|$)".into(),
            is_aws_secret_shape,
        ),
    ]
}

fn rules() -> Vec<Rule> {
    let mut specs = structural_specs();
    specs.extend(header_specs());
    specs.extend(assignment_specs());
    specs.extend(command_specs());
    specs.extend(prose_specs());
    specs.extend(spanish_prose_specs());
    specs.extend(provider_key_specs());
    specs.extend(shape_specs());
    Rule::compile_all(specs, Tier::Soft)
}
