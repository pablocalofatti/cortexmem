use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use super::detect::Detector;
use super::redact::engine::MARKER_PREFIX;

const MAX_CONCEPTS: usize = 8;
const MIN_WORD_LENGTH: usize = 3;
const MIN_FACT_LENGTH: usize = 20;
const MARKER_SUFFIX: char = ']';
pub const DEFAULT_KEYWORD_LIMIT: usize = 6;

/// Common English stop words to exclude from keyword extraction.
static STOP_WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "the", "a", "an", "and", "or", "but", "in", "on", "at", "to", "for", "of", "with", "by",
        "from", "as", "is", "was", "are", "were", "be", "been", "being", "have", "has", "had",
        "do", "does", "did", "will", "would", "could", "should", "may", "might", "can", "shall",
        "must", "not", "no", "nor", "so", "if", "then", "than", "that", "this", "these", "those",
        "it", "its", "my", "your", "his", "her", "our", "their", "we", "they", "them", "us", "he",
        "she", "who", "which", "what", "when", "where", "how", "all", "each", "every", "both",
        "few", "more", "most", "other", "some", "such", "only", "own", "same", "into", "over",
        "after", "before", "between", "under", "again", "further", "once", "also", "just", "about",
        "very", "there", "here", "out", "up", "down", "off", "any", "because", "through", "during",
        "above", "below", "while", "using", "used",
    ]
    .into_iter()
    .collect()
});

/// Simple suffix stemmer — reduces common English suffixes.
fn stem(word: &str) -> String {
    let w = word.to_lowercase();
    if w.len() < 5 {
        return w;
    }
    for suffix in &[
        "tion", "sion", "ment", "ness", "ance", "ence", "ible", "able", "ious", "eous",
    ] {
        if let Some(stripped) = w.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    for suffix in &["ing", "ted", "ied", "ies", "ers", "est"] {
        if let Some(stripped) = w.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    if let Some(stripped) = w.strip_suffix("ed")
        && stripped.len() > 2
    {
        return stripped.to_string();
    }
    if let Some(stripped) = w.strip_suffix('s')
        && !w.ends_with("ss")
        && w.len() > 4
    {
        return stripped.to_string();
    }
    w
}

/// `text` with every `[REDACTED:<kind>]` marker replaced by a space, so marker words never
/// become concepts.
fn without_redaction_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(MARKER_PREFIX) {
        let after = &rest[start + MARKER_PREFIX.len()..];
        let Some(len) = after.find(MARKER_SUFFIX) else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push(' ');
        rest = &after[len + MARKER_SUFFIX.len_utf8()..];
    }
    out.push_str(rest);
    out
}

/// Tokenize text into lowercase words, filtering out non-alpha and short tokens.
fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .map(|w| w.to_lowercase())
        .filter(|w| w.len() >= MIN_WORD_LENGTH)
        .collect()
}

/// Extract top-N keywords from text using TF scoring with stop word removal.
pub fn extract_keywords(text: &str, limit: usize) -> Vec<String> {
    extract_keywords_excluding(text, limit, &[])
}

/// The lowercase words of every value `detector` flags in `text`. A concept matching one of
/// them would copy a credential into a field no gate can recognise as one.
pub fn secret_words(detector: &Detector, text: &str) -> Vec<String> {
    detector
        .secret_values(text)
        .into_iter()
        .flat_map(|value| {
            let mut words = tokenize(value);
            words.push(value.to_lowercase());
            words
        })
        .collect()
}

/// Whether `concept` repeats any of `secret_words` (see [`secret_words`]).
pub fn is_secret_word(concept: &str, secret_words: &[String]) -> bool {
    let concept = concept.to_lowercase();
    secret_words
        .iter()
        .any(|word| concept.contains(word.as_str()))
}

/// [`extract_keywords`] without any word of a value `detector` flags in `text`.
pub fn extract_safe_keywords(text: &str, limit: usize, detector: &Detector) -> Vec<String> {
    extract_keywords_excluding(text, limit, &secret_words(detector, text))
}

fn extract_keywords_excluding(text: &str, limit: usize, excluded: &[String]) -> Vec<String> {
    if text.is_empty() {
        return vec![];
    }

    let tokens = tokenize(&without_redaction_markers(text));
    if tokens.is_empty() {
        return vec![];
    }

    // Count term frequency using stemmed forms
    let mut tf: HashMap<String, (usize, String)> = HashMap::with_capacity(tokens.len() / 2); // stem -> (count, original)
    for token in &tokens {
        if STOP_WORDS.contains(token.as_str()) || is_secret_word(token, excluded) {
            continue;
        }
        let stemmed = stem(token);
        if STOP_WORDS.contains(stemmed.as_str()) {
            continue;
        }
        let entry = tf.entry(stemmed).or_insert((0, token.clone()));
        entry.0 += 1;
    }

    // Sort by frequency descending, take top N
    let mut scored: Vec<(String, usize)> = tf
        .into_iter()
        .map(|(_, (count, original))| (original, count))
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1));

    scored
        .into_iter()
        .take(limit.min(MAX_CONCEPTS))
        .map(|(word, _)| word)
        .collect()
}

/// Extract declarative sentences as candidate facts.
/// Picks sentences that look like statements (not questions, not too short).
/// Excludes TODO/FIXME prefixes because they are task markers, not factual statements —
/// storing them as "facts" would pollute memory with stale action items.
pub fn extract_facts(text: &str, limit: usize) -> Vec<String> {
    text.split('.')
        .map(|s| s.trim().to_string())
        .filter(|s| {
            s.len() >= MIN_FACT_LENGTH
                && !s.ends_with('?')
                && !s.starts_with("TODO")
                && !s.starts_with("FIXME")
        })
        .take(limit)
        .map(|s| if s.ends_with('.') { s } else { format!("{s}.") })
        .collect()
}
