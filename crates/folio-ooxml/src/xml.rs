//! Writing XML parts.
//!
//! Every part of a package is written through [`XmlWriter`], which escapes
//! text and attribute values and leaves out the characters XML 1.0 cannot
//! hold, so no content can make a part that Office refuses to open. Parts
//! are only written here, never read.

use quick_xml::Writer;
use quick_xml::escape::escape;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};

/// A writer of one XML part: the declaration, then elements, without
/// indentation.
pub struct XmlWriter {
    inner: Writer<Vec<u8>>,
}

impl XmlWriter {
    /// Starts a part with the XML declaration Office writes
    /// (`version="1.0" encoding="UTF-8" standalone="yes"`).
    pub fn new() -> Self {
        let mut inner = Writer::new(Vec::new());
        // Writing into a `Vec` cannot fail.
        let _ = inner.write_event(Event::Decl(BytesDecl::new(
            "1.0",
            Some("UTF-8"),
            Some("yes"),
        )));
        let _ = inner.write_event(Event::Text(BytesText::from_escaped("\n")));
        Self { inner }
    }

    /// Opens an element with attributes, given as name and unescaped value.
    pub fn start(&mut self, name: &str, attrs: &[(&str, &str)]) {
        let tag = tag(name, attrs);
        let _ = self
            .inner
            .write_event(Event::Start(BytesStart::from_content(tag, name.len())));
    }

    /// Writes an element without content.
    pub fn empty(&mut self, name: &str, attrs: &[(&str, &str)]) {
        let tag = tag(name, attrs);
        let _ = self
            .inner
            .write_event(Event::Empty(BytesStart::from_content(tag, name.len())));
    }

    /// Closes the element `name`, which the caller opened last.
    pub fn end(&mut self, name: &str) {
        let _ = self.inner.write_event(Event::End(BytesEnd::new(name)));
    }

    /// Writes text, escaped.
    pub fn text(&mut self, text: &str) {
        let text = escape_text(text);
        let _ = self
            .inner
            .write_event(Event::Text(BytesText::from_escaped(text)));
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
        let _ = self
            .inner
            .write_event(Event::Text(BytesText::from_escaped(markup)));
    }

    /// The bytes of the part.
    pub fn finish(self) -> Vec<u8> {
        self.inner.into_inner()
    }
}

impl std::fmt::Debug for XmlWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("XmlWriter")
            .field("len", &self.inner.get_ref().len())
            .finish()
    }
}

impl Default for XmlWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// The content of a start tag: its name and attributes, values escaped.
fn tag(name: &str, attrs: &[(&str, &str)]) -> String {
    let mut tag = String::from(name);
    for (key, value) in attrs {
        tag.push(' ');
        tag.push_str(key);
        tag.push_str("=\"");
        tag.push_str(&escape_attr(value));
        tag.push('"');
    }
    tag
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
}
