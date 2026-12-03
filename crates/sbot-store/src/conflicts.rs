//! Conflict scoring for semantic memories.
//!
//! The scorer is intentionally simple and deterministic so conflict decisions
//! are explainable. Two memories are considered conflicting when:
//!
//! - their normalized titles are equal, or
//! - their normalized contents are equal, or
//! - the token Jaccard similarity of title+content is at least
//!   [`crate::CONFLICT_THRESHOLD`].
//!
//! Tokens are lowercase alphanumeric runs; common English stopwords are
//! removed. CJK text without spaces forms a single run, which makes exact
//! duplicates score `1.0` and unrelated CJK sentences score `0.0`; callers
//! should treat the score as a hint, not a semantic judgment.

use std::collections::BTreeSet;

/// Minimum token Jaccard similarity that counts as a conflict.
pub const CONFLICT_THRESHOLD: f32 = 0.5;

/// English stopwords removed before computing token overlap.
const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "being", "but", "by", "did", "do", "does",
    "for", "from", "had", "has", "have", "he", "her", "him", "his", "i", "if", "in", "is", "it",
    "its", "me", "my", "no", "not", "of", "on", "or", "our", "she", "so", "that", "the", "their",
    "them", "then", "there", "these", "they", "this", "those", "to", "was", "we", "were", "what",
    "when", "where", "which", "who", "will", "with", "you", "your",
];

/// Score how strongly two memories conflict.
///
/// Returns `1.0` when either normalized title or normalized content is equal,
/// otherwise token Jaccard similarity in `[0.0, 1.0]`. The function is pure and
/// does not perform I/O; the memory service applies
/// [`CONFLICT_THRESHOLD`] before superseding.
pub fn conflict_score(a_title: &str, a_content: &str, b_title: &str, b_content: &str) -> f32 {
    let a_title_norm = normalize(a_title);
    let b_title_norm = normalize(b_title);
    if !a_title_norm.is_empty() && a_title_norm == b_title_norm {
        return 1.0;
    }
    let a_content_norm = normalize(a_content);
    let b_content_norm = normalize(b_content);
    if !a_content_norm.is_empty() && a_content_norm == b_content_norm {
        return 1.0;
    }

    let a_tokens = tokens(a_title, a_content);
    let b_tokens = tokens(b_title, b_content);
    if a_tokens.is_empty() || b_tokens.is_empty() {
        return 0.0;
    }
    let intersection = a_tokens.intersection(&b_tokens).count() as f32;
    let union = a_tokens.union(&b_tokens).count() as f32;
    (intersection / union).clamp(0.0, 1.0)
}

/// Lowercase, trim, and collapse whitespace for exact-ish comparisons.
fn normalize(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lowercase alphanumeric tokens with stopwords removed.
fn tokens(title: &str, content: &str) -> BTreeSet<String> {
    let joined = format!("{title} {content}");
    let mut tokens = BTreeSet::new();
    let mut current = String::new();
    for ch in joined.chars() {
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else if !current.is_empty() {
            push_token(&mut tokens, &mut current);
        }
    }
    if !current.is_empty() {
        push_token(&mut tokens, &mut current);
    }
    tokens
}

fn push_token(tokens: &mut BTreeSet<String>, current: &mut String) {
    let token = std::mem::take(current);
    if !STOPWORDS.contains(&token.as_str()) {
        tokens.insert(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_title_or_content_scores_one() {
        assert_eq!(
            conflict_score("Deploy target", "staging cluster", "deploy target", "other"),
            1.0
        );
        assert_eq!(
            conflict_score(
                "One",
                "Deploy target is staging",
                "Two",
                "deploy   target is staging"
            ),
            1.0
        );
    }

    #[test]
    fn paraphrase_overlap_reaches_threshold() {
        let score = conflict_score(
            "Deploy target",
            "Deploy target is staging",
            "Deploy target",
            "Deploy target is production",
        );
        assert!(score >= CONFLICT_THRESHOLD, "score = {score}");
    }

    #[test]
    fn unrelated_memories_score_below_threshold() {
        let score = conflict_score(
            "Deploy target",
            "Deploy target is staging",
            "Lunch preference",
            "User prefers vegetarian meals",
        );
        assert!(score < CONFLICT_THRESHOLD, "score = {score}");
    }

    #[test]
    fn empty_text_is_not_a_conflict() {
        assert_eq!(conflict_score("", "", "", ""), 0.0);
    }
}
