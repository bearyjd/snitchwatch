//! Word splitters. STUB.

use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub struct QuoteSplit {
    pub words: Vec<Range<usize>>,
    pub balanced: bool,
}

pub fn quote_split(text: &str) -> QuoteSplit {
    QuoteSplit { words: vec![0..text.len()], balanced: true }
}

pub fn plain_split(text: &str) -> Vec<Range<usize>> {
    vec![0..text.len()]
}

pub fn inner_range(_text: &str, word: Range<usize>) -> Range<usize> {
    word
}
