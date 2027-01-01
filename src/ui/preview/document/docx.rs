//! Plain paragraphs from a DOCX, for when LibreOffice can't lay it out. Reads
//! only `word/document.xml`, with limits on how much it inflates and keeps.

use std::io::{BufReader, Read};
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;

/// Most of `word/document.xml` that is inflated.
const MAX_XML_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_PARAGRAPHS: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    Body,
    /// `Title` is level 0, `Heading1` level 1 and so on.
    Heading(u8),
    ListItem,
}

#[derive(Debug, PartialEq)]
pub struct Paragraph {
    pub style: Style,
    pub text: String,
}

pub struct Text {
    pub paragraphs: Vec<Paragraph>,
    /// The document had more than the limits kept.
    pub truncated: bool,
}

/// Blocking: the paragraphs of the DOCX at `path`, or `None` if it isn't one.
pub fn read(path: &Path) -> Option<Text> {
    let file = lark::media::open_regular(path).ok()?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).ok()?;
    let xml = zip.by_name("word/document.xml").ok()?;
    parse(BufReader::new(xml.take(MAX_XML_BYTES)))
}

fn parse(xml: impl std::io::BufRead) -> Option<Text> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut paragraphs = Vec::new();
    let mut size = 0;
    let mut current: Option<Paragraph> = None;
    // Inside `<w:t>`: field codes and deleted text live in other elements.
    let mut in_text = false;
    let truncated = loop {
        if paragraphs.len() >= MAX_PARAGRAPHS || size >= MAX_TEXT_BYTES {
            break true;
        }
        let event = match reader.read_event_into(&mut buf) {
            Ok(event) => event,
            // A cut-off or damaged part still shows what came before.
            Err(_) => break true,
        };
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"p" => {
                    let p = Paragraph {
                        style: Style::Body,
                        text: String::new(),
                    };
                    if empty {
                        paragraphs.push(p);
                    } else {
                        current = Some(p);
                    }
                }
                b"t" => in_text = !empty,
                b"pStyle" => {
                    if let (Some(p), Ok(Some(val))) =
                        (current.as_mut(), e.try_get_attribute("w:val"))
                    {
                        p.style = style(&String::from_utf8_lossy(&val.value));
                    }
                }
                b"numPr" => {
                    if let Some(p) = current.as_mut().filter(|p| p.style == Style::Body) {
                        p.style = Style::ListItem;
                    }
                }
                b"tab" => push(&mut current, "\t", &mut size),
                b"br" | b"cr" => push(&mut current, "\n", &mut size),
                _ => {}
            },
            Event::Text(e) if in_text => {
                if let Ok(text) = e.decode() {
                    push(&mut current, &text, &mut size);
                }
            }
            Event::GeneralRef(e) if in_text => {
                let text = match e.resolve_char_ref() {
                    Ok(Some(c)) => Some(c.to_string()),
                    _ => e
                        .decode()
                        .ok()
                        .and_then(|name| quick_xml::escape::resolve_predefined_entity(&name))
                        .map(str::to_string),
                };
                if let Some(text) = text {
                    push(&mut current, &text, &mut size);
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => paragraphs.extend(current.take()),
                _ => {}
            },
            Event::Eof => break false,
            _ => {}
        }
        buf.clear();
    };
    (!paragraphs.is_empty() || !truncated).then_some(Text {
        paragraphs,
        truncated,
    })
}

fn push(current: &mut Option<Paragraph>, text: &str, size: &mut usize) {
    if let Some(p) = current {
        p.text.push_str(text);
        *size += text.len();
    }
}

/// Word's built-in style IDs; custom styles read as body text.
fn style(id: &str) -> Style {
    let id = id.to_ascii_lowercase();
    if id == "title" {
        return Style::Heading(0);
    }
    match id.strip_prefix("heading").map(str::parse::<u8>) {
        Some(Ok(level @ 1..=9)) => Style::Heading(level),
        _ if id.starts_with("list") => Style::ListItem,
        _ => Style::Body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Report</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Costs &amp; risks</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Line one</w:t><w:br/><w:t>two</w:t><w:tab/><w:t>&#x2713;</w:t></w:r>
<w:r><w:instrText> PAGE </w:instrText><w:delText>gone</w:delText></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>
<w:p/>
</w:body></w:document>"#;

    #[test]
    fn reads_paragraphs_styles_and_breaks() {
        let text = parse(XML.as_bytes()).unwrap();
        let got: Vec<_> = text
            .paragraphs
            .iter()
            .map(|p| (p.style, p.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Style::Heading(0), "Report"),
                (Style::Heading(2), "Costs & risks"),
                (Style::Body, "Line one\ntwo\t✓"),
                (Style::ListItem, "Item"),
                (Style::Body, ""),
            ]
        );
        assert!(!text.truncated);
    }

    #[test]
    fn stops_at_the_text_limit() {
        let para = format!("<w:p><w:r><w:t>{}</w:t></w:r></w:p>", "x".repeat(1000));
        let xml = format!(
            "<w:document><w:body>{}</w:body></w:document>",
            para.repeat(2000)
        );
        let text = parse(xml.as_bytes()).unwrap();
        assert!(text.truncated);
        assert!(text.paragraphs.len() < 2000);
    }

    #[test]
    fn reads_a_docx_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        std::io::Write::write_all(&mut zip, XML.as_bytes()).unwrap();
        zip.finish().unwrap();
        assert_eq!(read(&path).unwrap().paragraphs.len(), 5);
        assert!(read(&dir.path().join("missing.docx")).is_none());
    }
}
