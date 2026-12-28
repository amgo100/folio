//! Writing XML parts.
//!
//! Every part of a package is written through [`XmlWriter`], which escapes
//! text and attribute values and leaves out the characters XML 1.0 cannot
//! hold, so no content can make a part that Office refuses to open. Parts
//! are only written here, never read.

use quick_xml::escape::escape;

/// A writer of one XML part: the declaration, then elements, without
/// indentation.
pub struct XmlWriter {
    /// The part so far.
    out: String,
}

impl XmlWriter {
    /// Starts a part with the XML declaration Office writes
    /// (`version="1.0" encoding="UTF-8" standalone="yes"`).
    pub fn new() -> Self {
        Self {
            out: "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n".into(),
        }
    }

    /// Opens an element with attributes, given as name and unescaped value.
    pub fn start(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.tag(name, attrs);
        self.out.push('>');
    }

    /// Writes an element without content.
    pub fn empty(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.tag(name, attrs);
        self.out.push_str("/>");
    }

    /// Closes the element `name`, which the caller opened last.
    pub fn end(&mut self, name: &str) {
        self.out.push_str("</");
        self.out.push_str(name);
        self.out.push('>');
    }

    /// Writes text, escaped.
    pub fn text(&mut self, text: &str) {
        match is_plain(text) {
            true => self.out.push_str(text),
            false => self.out.push_str(&escape_text(text)),
        }
    }

    /// Writes an element that holds only `text`.
    pub fn text_element(&mut self, name: &str, attrs: &[(&str, &str)], text: &str) {
        self.start(name, attrs);
        self.text(text);
        self.end(name);
    }

    /// Writes markup as it is. The caller vouches that it is well-formed:
    /// for constant fragments only.
    pub fn raw(&mut self, markup: &str) {
        self.out.push_str(markup);
    }

    /// The bytes of the part.
    pub fn finish(self) -> Vec<u8> {
        self.out.into_bytes()
    }

    /// Writes a tag up to its end: its name and attributes, values escaped.
    fn tag(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.out.push('<');
        self.out.push_str(name);
        for (key, value) in attrs {
            self.out.push(' ');
            self.out.push_str(key);
            self.out.push_str("=\"");
            match is_plain(value) {
                true => self.out.push_str(value),
                false => self.out.push_str(&escape_attr(value)),
            }
            self.out.push('"');
        }
    }
}

impl std::fmt::Debug for XmlWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("XmlWriter")
            .field("len", &self.out.len())
            .finish()
    }
}

impl Default for XmlWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether `text` is written as it is, in text and in attributes: nothing
/// in it is escaped or left out. Nearly every value is, and is copied in one
/// step. `false` also for some that need no change: the characters U+F000
/// to U+FFFF, two of which XML 1.0 cannot hold.
fn is_plain(text: &str) -> bool {
    !(text.bytes()).any(|b| b < b' ' || b == 0xEF || matches!(b, b'&' | b'<' | b'>' | b'"' | b'\''))
}

/// Whether XML 1.0 can hold `c` (its production `Char`).
pub fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// `text` without the characters XML 1.0 cannot hold, as the writer
/// writes it.
pub(crate) fn xml_chars(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().all(is_xml_char) {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(text.chars().filter(|&c| is_xml_char(c)).collect())
    }
}

/// Text content, escaped: `&`, `<`, `>` and quotes as entities, and a
/// carriage return as a character reference, so that a reader's
/// end-of-line handling keeps it.
fn escape_text(text: &str) -> String {
    escape(&*xml_chars(text)).replace('\r', "&#13;")
}

/// An attribute value, escaped: as text, and tabs and line ends as
/// character references, which a reader's attribute-value normalisation
/// would otherwise turn into spaces.
fn escape_attr(value: &str) -> String {
    escape(&*xml_chars(value))
        .replace('\t', "&#9;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_text_and_attributes() {
        let mut w = XmlWriter::new();
        w.start("a", &[("v", "x\"<&>\t\n")]);
        w.text("1 < 2 & \u{1}bell\r");
        w.end("a");
        w.empty("b", &[]);
        let out = String::from_utf8(w.finish()).unwrap();
        assert_eq!(
            out,
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <a v=\"x&quot;&lt;&amp;&gt;&#9;&#10;\">1 &lt; 2 &amp; bell&#13;</a><b/>"
        );
    }

    /// Text copied as it is, is what escaping it gives.
    #[test]
    fn plain_text_needs_no_escaping() {
        for c in '\0'..=char::MAX {
            let text = c.to_string();
            if is_plain(&text) {
                assert_eq!(escape_text(&text), text);
                assert_eq!(escape_attr(&text), text);
            }
        }
        for plain in ["w:val", "ł, 2 × 3\u{a0}m", ""] {
            assert!(is_plain(plain), "{plain}");
        }
    }
}
