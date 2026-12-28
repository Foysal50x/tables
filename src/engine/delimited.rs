//! CSV files and the tab-separated text spreadsheets exchange through the clipboard.

pub fn write(rows: impl IntoIterator<Item = Vec<String>>, sep: char) -> String {
    let mut out = String::new();
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for (j, cell) in row.iter().enumerate() {
            if j > 0 {
                out.push(sep);
            }
            if cell.contains([sep, '"', '\n', '\r']) {
                out.push('"');
                out.push_str(&cell.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(cell);
            }
        }
    }
    out
}

/// Reads quoted fields, any line ending, and one trailing newline.
pub fn read(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let _ = each(text, sep, |r, _, cell| {
        if r == rows.len() {
            rows.push(Vec::new());
        }
        rows[r].push(cell);
        Ok::<(), ()>(())
    });
    rows
}

/// Hands over each value with its row and column, until told to stop. Nothing is kept here, so
/// what a file takes up is for the caller to bound. Gives the row where a quote starts that
/// nothing ends, if there is one: the rest of the text is in its value.
pub fn each<E>(
    text: &str,
    sep: char,
    mut take: impl FnMut(usize, usize, String) -> Result<(), E>,
) -> Result<Option<usize>, E> {
    let mut chars = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .chars()
        .peekable();
    let (mut row, mut col, mut cell) = (0, 0, String::new());
    let mut quoted = false;
    let mut opened = 0;
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => {
                quoted = true;
                opened = row;
            }
            c if quoted => cell.push(c),
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if chars.peek().is_some() {
                    take(row, col, std::mem::take(&mut cell))?;
                    (row, col) = (row + 1, 0);
                }
            }
            c if c == sep => {
                take(row, col, std::mem::take(&mut cell))?;
                col += 1;
            }
            c => cell.push(c),
        }
    }
    take(row, col, cell)?;
    Ok(quoted.then_some(opened))
}
