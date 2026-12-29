//! As much of XML as Excel files have. Nothing outside the text is ever read, and the only
//! entities are the five that XML itself has.

use std::borrow::Cow;

pub enum Event<'a> {
    /// An element's name, without its namespace. `Reader::attr` has its attributes.
    Start(&'a str),
    End(&'a str),
    Text(Cow<'a, str>),
}

pub struct Reader<'a> {
    text: &'a str,
    /// The attributes of the last element that started, not yet decoded.
    attrs: Vec<(&'a str, &'a str)>,
    /// An element that ended where it started.
    closing: Option<&'a str>,
}

fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, name)| name)
}

const BROKEN: &str = "The file has a part that can’t be read.";

impl<'a> Reader<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text: text.trim_start_matches('\u{feff}'),
            attrs: Vec::new(),
            closing: None,
        }
    }

    pub fn attr(&self, name: &str) -> Option<Cow<'a, str>> {
        let (_, value) = self.attrs.iter().find(|(n, _)| *n == name)?;
        Some(decoded(value))
    }

    pub fn number<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.attr(name)?.parse().ok()
    }

    /// Whether an attribute that is on or off is on.
    pub fn is_on(&self, name: &str, unsaid: bool) -> bool {
        self.attr(name)
            .map_or(unsaid, |v| matches!(&*v, "1" | "true" | "on"))
    }

    /// Takes the text up to `end`, and skips that too.
    fn until(&mut self, end: &str) -> Result<&'a str, String> {
        let (text, rest) = self.text.split_once(end).ok_or(BROKEN)?;
        self.text = rest;
        Ok(text)
    }

    pub fn next(&mut self) -> Result<Option<Event<'a>>, String> {
        if let Some(name) = self.closing.take() {
            return Ok(Some(Event::End(name)));
        }
        loop {
            if self.text.is_empty() {
                return Ok(None);
            }
            let Some(rest) = self.text.strip_prefix('<') else {
                let end = self.text.find('<').unwrap_or(self.text.len());
                let (text, rest) = self.text.split_at(end);
                self.text = rest;
                return Ok(Some(Event::Text(decoded(text))));
            };
            self.text = rest;
            if rest.starts_with('?') {
                self.until("?>")?;
            } else if rest.starts_with("!--") {
                self.until("-->")?;
            } else if let Some(rest) = rest.strip_prefix("![CDATA[") {
                self.text = rest;
                return Ok(Some(Event::Text(self.until("]]>")?.into())));
            } else if rest.starts_with('!') {
                // Excel files declare no types or entities.
                return Err(BROKEN.into());
            } else if let Some(rest) = rest.strip_prefix('/') {
                self.text = rest;
                return Ok(Some(Event::End(local(self.until(">")?.trim_end()))));
            } else {
                return self.start().map(Some);
            }
        }
    }

    fn start(&mut self) -> Result<Event<'a>, String> {
        let end = (self.text)
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
            .ok_or(BROKEN)?;
        let (name, rest) = self.text.split_at(end);
        let name = local(name);
        self.text = rest;
        self.attrs.clear();
        loop {
            self.text = self.text.trim_start();
            if let Some(rest) = self.text.strip_prefix('>') {
                self.text = rest;
                break;
            }
            if let Some(rest) = self.text.strip_prefix("/>") {
                self.text = rest;
                self.closing = Some(name);
                break;
            }
            let attr = local(self.until("=")?.trim_end());
            let value = self.text.trim_start();
            let quote = if value.starts_with('"') { "\"" } else { "'" };
            self.text = value.strip_prefix(quote).ok_or(BROKEN)?;
            let value = self.until(quote)?;
            self.attrs.push((attr, value));
        }
        Ok(Event::Start(name))
    }
}

fn decoded(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let known = after.split_once(';').and_then(|(name, after)| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let code = name.strip_prefix('#')?;
                    let n = match code.strip_prefix('x') {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => code.parse(),
                    };
                    char::from_u32(n.ok()?)?
                }
            };
            Some((c, after))
        });
        match known {
            Some((c, after)) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.into()
}

/// Text as it is written between tags or in an attribute.
pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            // XML has no way to write these.
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}
