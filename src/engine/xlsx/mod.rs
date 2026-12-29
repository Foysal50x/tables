//! Excel files: a table's sheets with their formulas and looks, and what of them is left out.

mod colors;
mod formula;
mod read;
#[cfg(test)]
mod tests;
mod write;
mod xml;
mod zip;

pub use colors::Colors;
pub use read::read;
pub use write::write;

const TOO_LARGE: &str = "The file is too large. Split it into smaller files.";

/// How wide Excel takes a digit to be, in which it measures columns.
const DIGIT: f32 = 7.0;

/// Whether a file is a zip, as Excel files are.
pub fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Something left out of a file or a table, and how often.
#[derive(Default)]
pub struct Notes(Vec<(&'static str, usize)>);

impl Notes {
    fn add(&mut self, what: &'static str, n: usize) {
        if n == 0 {
            return;
        }
        match self.0.iter_mut().find(|(w, _)| *w == what) {
            Some((_, count)) => *count += n,
            None => self.0.push((what, n)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// A line for each, with how often.
    pub fn lines(&self) -> Vec<String> {
        (self.0.iter())
            .map(|(what, n)| format!("{what} ({})", super::value::grouped(*n as f64, 0)))
            .collect()
    }
}
