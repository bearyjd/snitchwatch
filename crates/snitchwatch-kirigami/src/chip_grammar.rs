//! The search-chip grammar shared by the Connections live search
//! (`connections::filter`) and the History filter bar (`history_filter`).
//!
//! A query is whitespace-separated tokens; a double-quoted phrase stays in one
//! token; a token `prefix:value` with a known prefix is a typed term. This
//! module owns only that grammar: what a term then *means* stays with each
//! page (live row matching, or the History wire filter). Parsing stays in Rust
//! ("do not reimplement filtering in QML"). Qt-free, pure.

/// The prefixes both pages understand.
pub const SHARED_PREFIXES: [&str; 5] = ["verdict", "app", "host", "port", "country"];

/// Prefixes only the History filter bar understands. Connections treats them
/// as free text, exactly as before they existed.
pub const HISTORY_PREFIXES: [&str; 3] = ["answered", "proto", "rule"];

/// One whitespace-separated token of a query, with where it sits in the text.
///
/// `Debug` shows the shape, never the text: a token can be a path or a host.
#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    /// The token with its quote characters removed.
    pub text: String,
    /// True when the token started with a quote: a phrase is always free
    /// text, even if it contains a colon.
    pub phrase: bool,
    /// Byte range of the token in the query, quotes included.
    pub start: usize,
    pub end: usize,
    /// A quote was opened and never closed, so the token took the rest of the
    /// string.
    pub unterminated: bool,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("len", &self.text.len())
            .field("phrase", &self.phrase)
            .field("unterminated", &self.unterminated)
            .finish()
    }
}

/// Split `query` on whitespace, keeping a double-quoted phrase together with
/// its quotes stripped. An unterminated quote takes the rest of the string.
///
/// Known limitation: there is no escape for a literal `"` inside a value, so a
/// value holding one (a rule named `a"b`) cannot be searched exactly; it fails
/// closed (a blocking unclosed-quote chip, or `"a""b"` reads as `ab`).
///
/// The spans let the chips (`chips.rs`) cut one token out of the original
/// text without rewriting the rest.
pub fn tokenize(query: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut started_quoted = false;
    let mut start = 0;
    let mut end = 0;
    let mut in_token = false;
    let mut in_quote = false;
    for (idx, ch) in query.char_indices() {
        match ch {
            '"' => {
                if !in_token {
                    in_token = true;
                    started_quoted = true;
                    start = idx;
                }
                in_quote = !in_quote;
                end = idx + ch.len_utf8();
            }
            c if c.is_whitespace() && !in_quote => {
                if in_token {
                    tokens.push(Token {
                        text: std::mem::take(&mut current),
                        phrase: started_quoted,
                        start,
                        end,
                        unterminated: false,
                    });
                    in_token = false;
                    started_quoted = false;
                }
            }
            c => {
                if !in_token {
                    in_token = true;
                    start = idx;
                }
                current.push(c);
                end = idx + c.len_utf8();
            }
        }
    }
    if in_token {
        tokens.push(Token {
            text: current,
            phrase: started_quoted,
            start,
            end,
            unterminated: in_quote,
        });
    }
    tokens
}

/// [`tokenize`] without the spans.
pub fn split_tokens(query: &str) -> Vec<(String, bool)> {
    tokenize(query)
        .into_iter()
        .map(|t| (t.text, t.phrase))
        .collect()
}
