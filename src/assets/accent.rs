use std::ops::Range;

use quick_xml::{events::Event, Reader};

/// Recolors Breeze artwork while preserving the original SVG bytes around the color.
pub(super) fn rewrite(svg: &mut Vec<u8>, accent: &str) {
    if let Some(range) = accent_range(svg) {
        svg.splice(range, std::iter::once(b'#').chain(accent.bytes()));
    }
}

fn accent_range(svg: &[u8]) -> Option<Range<usize>> {
    let mut reader = Reader::from_reader(svg);
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag)
                if tag.local_name().as_ref() == b"style"
                    && tag
                        .try_get_attribute("id")
                        .ok()
                        .flatten()
                        .is_some_and(|id| id.value.as_ref() == b"current-color-scheme") =>
            {
                let span = reader.read_to_end(tag.name()).ok()?;
                let start = span.start as usize;
                let css = std::str::from_utf8(svg.get(start..span.end as usize)?).ok()?;
                let range = css_accent_range(css)?;
                return Some(start + range.start..start + range.end);
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

fn css_accent_range(css: &str) -> Option<Range<usize>> {
    let css_body = css.trim_start();
    let mut offset = css.len() - css_body.len();
    let css_body = if let Some(body) = css_body.strip_prefix("<![CDATA[") {
        offset += "<![CDATA[".len();
        body
    } else {
        css_body
    };
    for rule in css_body.split_inclusive('}') {
        let rule_start = offset;
        offset += rule.len();
        let Some((selector, declarations)) = rule.trim_end_matches('}').split_once('{') else {
            continue;
        };
        if selector.trim() != ".ColorScheme-Accent" {
            continue;
        }
        let mut declaration_start = rule_start + selector.len() + 1;
        for declaration in declarations.split(';') {
            if let Some((name, value)) = declaration.split_once(':') {
                if name.trim() == "color" {
                    let color = value.split('!').next()?.trim();
                    let start =
                        declaration_start + name.len() + 1 + value.len() - value.trim_start().len();
                    return Some(start..start + color.len());
                }
            }
            declaration_start += declaration.len() + 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_only_the_breeze_accent_rule() {
        let source = r##"<svg><style>.ColorScheme-Accent { color:#3daee9; }</style>
<style type="text/css" id='current-color-scheme'>
  .ColorScheme-Text { color:#3daee9; }
  .ColorScheme-Accent { fill:#3daee9; color: #3daee9 ; }
  .Other { color:#3daee9; }
</style><path fill="#3daee9"/></svg>"##;
        let expected = source.replace("color: #3daee9 ;", "color: #9b6bd6 ;");
        let mut svg = source.as_bytes().to_vec();
        rewrite(&mut svg, "9b6bd6");
        assert_eq!(svg, expected.as_bytes());
    }

    #[test]
    fn leaves_svg_without_the_breeze_style_byte_for_byte() {
        let source =
            b"<svg>\r\n <style id='other'>.ColorScheme-Accent{color:#3daee9}</style>\n</svg>";
        let mut svg = source.to_vec();
        rewrite(&mut svg, "9b6bd6");
        assert_eq!(svg, source);
    }
}
