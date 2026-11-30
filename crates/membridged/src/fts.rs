//! FTS5 query escaping.
//!
//! User text is never interpolated into a `MATCH` expression as syntax. It is
//! split into runs of Unicode letters, digits and underscores; every run is
//! quoted and joined with an explicit `AND`. The resulting string only
//! contains literal terms and FTS5's quoted-string delimiters, so reserved
//! operators such as `AND`, `OR`, `NOT`, `NEAR`, `*`, `^`, `:` and parentheses
//! cannot change the query structure. Punctuation also separates terms, so a
//! path such as `C:\repo\file.rs` searches its individual components instead
//! of becoming one unusable concatenated token.

/// Escape free-form user text into a safe FTS5 `MATCH` expression.
///
/// Returns `None` when the input contains no searchable term. Callers should
/// treat that as "no text filter" instead of passing an empty `MATCH`.
pub fn escape(input: &str) -> Option<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut current = String::new();

    for ch in input.chars() {
        if ch == '_' || ch.is_alphanumeric() {
            current.push(ch);
        } else {
            flush_term(&mut current, &mut terms);
        }
    }
    flush_term(&mut current, &mut terms);

    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" AND "))
    }
}

fn flush_term(current: &mut String, terms: &mut Vec<String>) {
    if current.is_empty() {
        return;
    }

    let term = std::mem::take(current);
    // `term` can only contain letters, digits and underscores, so it cannot
    // contain a double quote or any FTS5 operator. Quoting is still applied to
    // keep the contract explicit and make future tokenizer changes safe by
    // construction.
    terms.push(format!("\"{term}\""));
}

#[cfg(test)]
mod tests {
    use super::escape;

    #[test]
    fn keeps_plain_words() {
        assert_eq!(
            escape("unrestricted tool"),
            Some("\"unrestricted\" AND \"tool\"".to_owned())
        );
    }

    #[test]
    fn neutralizes_operators() {
        assert_eq!(
            escape("AND OR NOT NEAR"),
            Some("\"AND\" AND \"OR\" AND \"NOT\" AND \"NEAR\"".to_owned())
        );
        assert_eq!(
            escape("foo* bar^ baz: (qux)"),
            Some("\"foo\" AND \"bar\" AND \"baz\" AND \"qux\"".to_owned())
        );
    }

    #[test]
    fn neutralizes_quotes_and_paths() {
        assert_eq!(
            escape("he said \"hi\""),
            Some("\"he\" AND \"said\" AND \"hi\"".to_owned())
        );
        assert_eq!(
            escape(r"C:\Users\llm\repo\file.rs"),
            Some("\"C\" AND \"Users\" AND \"llm\" AND \"repo\" AND \"file\" AND \"rs\"".to_owned())
        );
    }

    #[test]
    fn drops_unsearchable_input() {
        assert_eq!(escape(""), None);
        assert_eq!(escape("   "), None);
        assert_eq!(escape("*** --- ^^^"), None);
        assert_eq!(escape("\0\0"), None);
    }

    #[test]
    fn supports_unicode_words() {
        assert_eq!(
            escape("белешка памћење"),
            Some("\"белешка\" AND \"памћење\"".to_owned())
        );
    }

    #[test]
    fn never_emits_a_bare_quote() {
        let corpus = [
            "\"",
            "\"\"\"",
            "a\"b",
            "NEAR(a b, 2)",
            "title:secret",
            "{a b}",
            "a-b-c",
            "emoji 😀 test",
            "\u{7f}\u{1f}",
        ];

        for input in corpus {
            if let Some(query) = escape(input) {
                let quotes = query.matches('"').count();
                assert_eq!(quotes % 2, 0, "unbalanced quoting in {query:?}");
                assert!(!query.contains("\"\""), "empty quoted term in {query:?}");
            }
        }
    }
}
