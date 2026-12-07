use crate::model::WeightRequest;

use super::diagnostics::{SubtitleWarning, SubtitleWarningKind, is_valid_ass_encoding};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssDocument {
    pub wrap_style: u8,
    pub subset_comments: Vec<(usize, String)>,
    pub embedded_fonts: Vec<(usize, String)>,
    pub has_script_info_section: bool,
    pub has_v4_plus_styles_section: bool,
    pub has_events_section: bool,
    pub has_embedded_fonts_section: bool,
    pub extra_sections: Vec<(usize, String)>,
    pub styles: Vec<AssStyle>,
    pub dialogues: Vec<AssDialogue>,
    pub syntax_warnings: Vec<SubtitleWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssStyle {
    pub line: usize,
    pub name: String,
    pub font_name: String,
    pub weight: WeightRequest,
    pub is_italic: bool,
    pub encoding: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssDialogue {
    pub line: usize,
    pub start: Option<String>,
    pub end: Option<String>,
    pub style: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    ScriptInfo,
    Styles,
    Events,
    Fonts,
    Graphics,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct StyleFormat {
    field_count: usize,
    name_index: usize,
    font_name_index: usize,
    bold_index: Option<usize>,
    italic_index: Option<usize>,
    encoding_index: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct EventFormat {
    field_count: usize,
    start_index: Option<usize>,
    end_index: Option<usize>,
    style_index: usize,
}

pub fn parse_ass(text: &str) -> AssDocument {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut document = AssDocument::default();
    let mut section = Section::ScriptInfo;
    let mut style_format = None;
    let mut event_format = None;

    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();

        if let Some((next_section, raw_section_name)) = parse_section(trimmed) {
            section = next_section;
            if raw_section_name.eq_ignore_ascii_case("Script Info") {
                document.has_script_info_section = true;
            } else if raw_section_name.eq_ignore_ascii_case("V4+ Styles") {
                document.has_v4_plus_styles_section = true;
            } else if raw_section_name.eq_ignore_ascii_case("Events") {
                document.has_events_section = true;
            } else {
                document
                    .extra_sections
                    .push((line_no, raw_section_name.to_owned()));
            }
            if section == Section::Fonts {
                document.has_embedded_fonts_section = true;
            }
            continue;
        }

        match section {
            Section::ScriptInfo => {
                if let Some(rest) = strip_prefix_ci(trimmed, "; Font Subset:") {
                    let mapping = rest.trim();
                    if !mapping.is_empty() {
                        document.subset_comments.push((line_no, mapping.to_owned()));
                    }
                    continue;
                }

                if let Some(rest) = strip_prefix_ci(trimmed, "WrapStyle:")
                    && let Ok(ws) = rest.trim().parse::<u8>()
                    && ws <= 3
                {
                    document.wrap_style = ws;
                }
            }
            Section::Fonts => {
                if let Some(rest) = strip_prefix_ci(trimmed, "fontname:") {
                    let item_name = rest.trim();
                    if item_name.is_empty() {
                        document.syntax_warnings.push(SubtitleWarning {
                            kind: SubtitleWarningKind::AssSyntax,
                            line: Some(line_no),
                            item: "Embedded Section".to_owned(),
                            message: format!("Illegal empty fontname: {trimmed}"),
                        });
                    } else {
                        document
                            .embedded_fonts
                            .push((line_no, item_name.to_owned()));
                    }
                }
            }
            Section::Graphics => {
                if let Some(rest) = strip_prefix_ci(trimmed, "filename:")
                    && rest.trim().is_empty()
                {
                    document.syntax_warnings.push(SubtitleWarning {
                        kind: SubtitleWarningKind::AssSyntax,
                        line: Some(line_no),
                        item: "Embedded Section".to_owned(),
                        message: format!("Illegal empty filename: {trimmed}"),
                    });
                }
            }
            Section::Styles => {
                if let Some(rest) = strip_prefix_ci(trimmed, "Format:") {
                    style_format = parse_style_format(rest);
                    continue;
                }

                let Some(rest) = strip_prefix_ci(trimmed, "Style:") else {
                    continue;
                };
                let Some(format) = style_format else {
                    document.syntax_warnings.push(SubtitleWarning {
                        kind: SubtitleWarningKind::AssSyntax,
                        line: Some(line_no),
                        item: "Style".to_owned(),
                        message: "Style definition appears before Format line".to_owned(),
                    });
                    continue;
                };
                if let Some(style) =
                    parse_style_line(line_no, rest, format, &mut document.syntax_warnings)
                {
                    document.styles.push(style);
                }
            }
            Section::Events => {
                if let Some(rest) = strip_prefix_ci(trimmed, "Format:") {
                    event_format = parse_event_format(line_no, rest, &mut document.syntax_warnings);
                    continue;
                }

                let Some(rest) = strip_prefix_ci(trimmed, "Dialogue:") else {
                    continue;
                };
                let Some(format) = event_format else {
                    document.syntax_warnings.push(SubtitleWarning {
                        kind: SubtitleWarningKind::AssSyntax,
                        line: Some(line_no),
                        item: "Dialogue".to_owned(),
                        message: "Dialogue line appears before Format line".to_owned(),
                    });
                    continue;
                };
                if let Some(dialogue) =
                    parse_dialogue_line(line_no, rest, format, &mut document.syntax_warnings)
                {
                    document.dialogues.push(dialogue);
                }
            }
            Section::Other => {}
        }
    }

    document
}

fn parse_section(line: &str) -> Option<(Section, &str)> {
    let section = line.strip_prefix('[')?.strip_suffix(']')?.trim();

    let kind = if section.eq_ignore_ascii_case("Script Info") {
        Section::ScriptInfo
    } else if section.eq_ignore_ascii_case("V4+ Styles")
        || section.eq_ignore_ascii_case("V4 Styles")
    {
        Section::Styles
    } else if section.eq_ignore_ascii_case("Events") {
        Section::Events
    } else if section.eq_ignore_ascii_case("Fonts") {
        Section::Fonts
    } else if section.eq_ignore_ascii_case("Graphics") {
        Section::Graphics
    } else {
        Section::Other
    };

    Some((kind, section))
}

fn parse_style_format(rest: &str) -> Option<StyleFormat> {
    let fields = parse_format_fields(rest);
    let name_index = find_field(&fields, "Name")?;
    let font_name_index = find_field(&fields, "Fontname")?;
    let bold_index = find_field(&fields, "Bold");
    let italic_index = find_field(&fields, "Italic");
    let encoding_index = find_field(&fields, "Encoding");

    Some(StyleFormat {
        field_count: fields.len(),
        name_index,
        font_name_index,
        bold_index,
        italic_index,
        encoding_index,
    })
}

fn parse_event_format(
    line_no: usize,
    rest: &str,
    warnings: &mut Vec<SubtitleWarning>,
) -> Option<EventFormat> {
    let fields = parse_format_fields(rest);
    let start_index = find_field(&fields, "Start");
    let end_index = find_field(&fields, "End");
    let Some(style_index) = find_field(&fields, "Style") else {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Format".to_owned(),
            message: "[Events] Format is missing required 'Style' field".to_owned(),
        });
        return None;
    };
    let Some(text_index) = find_field(&fields, "Text") else {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Format".to_owned(),
            message: "[Events] Format is missing required 'Text' field".to_owned(),
        });
        return None;
    };
    if text_index + 1 != fields.len() {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Format".to_owned(),
            message: "[Events] Format requires 'Text' to be the last field".to_owned(),
        });
        return None;
    }

    Some(EventFormat {
        field_count: fields.len(),
        start_index,
        end_index,
        style_index,
    })
}

fn parse_style_line(
    line_no: usize,
    rest: &str,
    format: StyleFormat,
    warnings: &mut Vec<SubtitleWarning>,
) -> Option<AssStyle> {
    let Some(fields) = split_fields(rest, format.field_count) else {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Style".to_owned(),
            message: format!(
                "Malformed Style line (expected {} fields)",
                format.field_count
            ),
        });
        return None;
    };

    let raw_name = fields.get(format.name_index)?.trim();
    let cleaned_name_check = raw_name.trim_start_matches('*').trim();
    if cleaned_name_check.is_empty() {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Style".to_owned(),
            message: "Illegal empty Style Name".to_owned(),
        });
        return None;
    }

    let raw_font = fields.get(format.font_name_index)?.trim();
    if raw_font.is_empty()
        || raw_font == "@"
        || raw_font
            .strip_prefix('@')
            .is_some_and(|s| s.trim().is_empty())
    {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: format!("Style '{raw_name}'"),
            message: format!("Illegal Fontname '{raw_font}'"),
        });
        return None;
    }

    let weight = if let Some(bold_idx) = format.bold_index {
        let raw_bold = fields[bold_idx].trim();
        match raw_bold.parse::<i32>() {
            Ok(0) => WeightRequest::Regular,
            Ok(-1 | 1) => WeightRequest::Bold,
            Ok(w) if (2..=1000).contains(&w) => WeightRequest::Numeric(w as u16),
            _ => {
                warnings.push(SubtitleWarning {
                    kind: SubtitleWarningKind::AssSyntax,
                    line: Some(line_no),
                    item: format!("Style '{raw_name}'"),
                    message: format!("Illegal Bold setting '{raw_bold}'"),
                });
                WeightRequest::Regular
            }
        }
    } else {
        WeightRequest::Regular
    };

    let is_italic = if let Some(italic_idx) = format.italic_index {
        let raw_italic = fields[italic_idx].trim();
        match raw_italic.parse::<i32>() {
            Ok(0) => false,
            Ok(-1 | 1) => true,
            _ => {
                warnings.push(SubtitleWarning {
                    kind: SubtitleWarningKind::AssSyntax,
                    line: Some(line_no),
                    item: format!("Style '{raw_name}'"),
                    message: format!("Illegal Italic setting '{raw_italic}'"),
                });
                false
            }
        }
    } else {
        false
    };

    let encoding = if let Some(enc_idx) = format.encoding_index {
        let raw_enc = fields[enc_idx].trim();
        match raw_enc.parse::<i32>() {
            Ok(enc) if is_valid_ass_encoding(enc) => enc as u16,
            Ok(enc) => {
                warnings.push(SubtitleWarning {
                    kind: SubtitleWarningKind::AssSyntax,
                    line: Some(line_no),
                    item: format!("Style '{raw_name}'"),
                    message: format!("Illegal ASS Encoding charset '{enc}'"),
                });
                u16::try_from(enc).unwrap_or(1)
            }
            Err(_) => {
                warnings.push(SubtitleWarning {
                    kind: SubtitleWarningKind::AssSyntax,
                    line: Some(line_no),
                    item: format!("Style '{raw_name}'"),
                    message: format!("Illegal non-numeric Encoding '{raw_enc}'"),
                });
                1
            }
        }
    } else {
        1
    };

    Some(AssStyle {
        line: line_no,
        name: raw_name.to_owned(),
        font_name: raw_font.to_owned(),
        weight,
        is_italic,
        encoding,
    })
}

fn parse_dialogue_line(
    line_no: usize,
    rest: &str,
    format: EventFormat,
    warnings: &mut Vec<SubtitleWarning>,
) -> Option<AssDialogue> {
    let Some(fields) = split_fields(rest, format.field_count) else {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Dialogue".to_owned(),
            message: format!(
                "Malformed Dialogue line (expected {} fields)",
                format.field_count
            ),
        });
        return None;
    };

    let start = format.start_index.map(|idx| fields[idx].trim().to_owned());
    let end = format.end_index.map(|idx| fields[idx].trim().to_owned());

    if start.as_deref().is_some_and(str::is_empty) {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Dialogue".to_owned(),
            message: "Illegal empty Start timestamp".to_owned(),
        });
        return None;
    }

    if end.as_deref().is_some_and(str::is_empty) {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Dialogue".to_owned(),
            message: "Illegal empty End timestamp".to_owned(),
        });
        return None;
    }

    let raw_style = fields.get(format.style_index)?.trim();
    if raw_style.trim_start_matches('*').trim().is_empty() {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::AssSyntax,
            line: Some(line_no),
            item: "Dialogue".to_owned(),
            message: "Illegal empty Style reference in Dialogue".to_owned(),
        });
        return None;
    }

    Some(AssDialogue {
        line: line_no,
        start,
        end,
        style: raw_style.to_owned(),
        text: (*fields.last()?).to_owned(),
    })
}

fn parse_format_fields(rest: &str) -> Vec<String> {
    rest.split(',')
        .map(|field| field.trim().to_owned())
        .collect()
}

fn find_field(fields: &[String], name: &str) -> Option<usize> {
    fields
        .iter()
        .position(|field| field.eq_ignore_ascii_case(name))
}

fn split_fields(rest: &str, expected_field_count: usize) -> Option<Vec<&str>> {
    if expected_field_count == 0 {
        return None;
    }

    let fields = rest.splitn(expected_field_count, ',').collect::<Vec<_>>();
    (fields.len() == expected_field_count).then_some(fields)
}

fn strip_prefix_ci<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let actual_prefix = line.get(..prefix.len())?;

    if actual_prefix.eq_ignore_ascii_case(prefix) {
        line.get(prefix.len()..)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v4_plus_and_v4_styles_with_custom_format_order() {
        let doc = parse_ass(concat!(
            "[V4 Styles]\n",
            "Format: Fontname, Name, Fontsize\n",
            "Style: SimHei, Heading, 24\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Bold, Italic, Encoding\n",
            "Style: Default, Arial, -1, 0, 1\n",
            "[Events]\n",
            "Format: Layer, Start, End, Style, Text\n",
            "Dialogue: 0,0:00:00.00,0:00:05.00,Heading,Hello\n",
        ));

        assert_eq!(doc.styles.len(), 2);
        assert_eq!(doc.styles[0].name, "Heading");
        assert_eq!(doc.styles[0].font_name, "SimHei");
        assert_eq!(doc.styles[0].weight, WeightRequest::Regular);
        assert_eq!(doc.styles[1].name, "Default");
        assert_eq!(doc.styles[1].font_name, "Arial");
        assert_eq!(doc.styles[1].weight, WeightRequest::Bold);
        assert_eq!(doc.dialogues.len(), 1);
        assert_eq!(doc.dialogues[0].style, "Heading");
        assert_eq!(doc.dialogues[0].text, "Hello");
    }

    #[test]
    fn dialogue_text_preserves_embedded_commas() {
        let doc = parse_ass(concat!(
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,one, two, three\n",
        ));

        assert_eq!(doc.dialogues.len(), 1);
        assert_eq!(doc.dialogues[0].text, "one, two, three");
    }

    #[test]
    fn records_warnings_for_lines_before_format_and_bad_encoding() {
        let doc = parse_ass(concat!(
            "[Script Info]\n",
            "; Font Subset: ABCDEF12 - Source Han Sans SC\n",
            "WrapStyle: 2\n",
            "[v4+ styles]\n",
            "style: BeforeFormat, Arial\n",
            "format: Name, Fontname, Encoding\n",
            "; Comment line\n",
            "STYLE: Default, Noto Sans, 999\n",
            "[Fonts]\n",
            "fontname: custom_0.ttf\n",
            "[events]\n",
            "dialogue: Default, before format\n",
            "FORMAT: Style, Text\n",
            "DIALOGUE: Default, kept\n",
        ));

        assert_eq!(doc.wrap_style, 2);
        assert_eq!(doc.subset_comments.len(), 1);
        assert!(doc.has_embedded_fonts_section);
        assert_eq!(doc.embedded_fonts.len(), 1);
        assert_eq!(doc.styles.len(), 1);
        assert_eq!(doc.dialogues.len(), 1);
        // Warnings: Style before Format, illegal Encoding 999, Dialogue before Format
        assert_eq!(doc.syntax_warnings.len(), 3);
        assert_eq!(doc.extra_sections, vec![(9, "Fonts".to_owned())]);
    }

    #[test]
    fn records_extra_sections_outside_core_ass_sections() {
        let doc = parse_ass(concat!(
            "[Script Info]\n",
            "Title: Demo\n",
            "[Aegisub Project Garbage]\n",
            "Last Style Storage: Default\n",
            "[v4+ styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default, Arial\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default, Hello\n",
            "[Aegisub Extradata]\n",
            "Data: 1,a,b\n",
        ));

        assert!(doc.has_script_info_section);
        assert!(doc.has_v4_plus_styles_section);
        assert!(doc.has_events_section);
        assert_eq!(
            doc.extra_sections,
            vec![
                (3, "Aegisub Project Garbage".to_owned()),
                (11, "Aegisub Extradata".to_owned()),
            ]
        );
    }

    #[test]
    fn tracks_missing_core_ass_sections() {
        let doc = parse_ass(concat!(
            "Title: Missing Script Info Header\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default, Arial\n",
        ));

        assert!(!doc.has_script_info_section);
        assert!(doc.has_v4_plus_styles_section);
        assert!(!doc.has_events_section);
        assert!(doc.extra_sections.is_empty());
    }

    #[test]
    fn strips_leading_bom_and_rejects_non_trailing_text_column() {
        let doc = parse_ass(concat!(
            "\u{FEFF}[Script Info]\n",
            "Title: BOM Test\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default, Arial\n",
            "[Graphics]\n",
            "filename: logo.png\n",
            "[Events]\n",
            "Format: Text, Style\n",
            "Dialogue: Hello, world, Default\n",
        ));

        assert!(doc.has_script_info_section);
        assert!(!doc.has_embedded_fonts_section);
        assert!(doc.embedded_fonts.is_empty());
        assert!(doc.dialogues.is_empty());
        assert!(
            doc.syntax_warnings
                .iter()
                .any(|w| w.message.contains("'Text' to be the last field"))
        );
    }
}
