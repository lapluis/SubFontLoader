use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};

use crate::model::{FontSpecRequest, WeightRequest, normalize_font_name};

use super::{
    ass::{self, AssDialogue},
    compat::{FontUsageContext, evaluate_font_compatibility},
    diagnostics::{SubtitleWarning, SubtitleWarningKind, is_valid_ass_encoding},
    encoding,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtitleAnalyzeOptions {
    pub skip_zero_duration: bool,
}

impl Default for SubtitleAnalyzeOptions {
    fn default() -> Self {
        Self {
            skip_zero_duration: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtitleFontUsage {
    pub declared_fonts: BTreeSet<String>,
    pub required_fonts: BTreeSet<String>,
    pub declared_but_unused_fonts: BTreeSet<String>,
    pub inline_fonts: BTreeSet<String>,
    pub missing_styles: BTreeSet<String>,
    pub required_specs: BTreeSet<FontSpecRequest>,
    pub spec_chars: BTreeMap<FontSpecRequest, BTreeMap<char, BTreeSet<usize>>>,
    pub used_contexts: Vec<FontUsageContext>,
    pub warnings: Vec<SubtitleWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleFileError {
    pub path: PathBuf,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtitleFontReport {
    pub files: BTreeMap<PathBuf, SubtitleFontUsage>,
    pub failed_files: Vec<SubtitleFileError>,
    pub declared_fonts: BTreeSet<String>,
    pub required_fonts: BTreeSet<String>,
    pub declared_but_unused_fonts: BTreeSet<String>,
    pub inline_fonts: BTreeSet<String>,
    pub missing_styles: BTreeSet<String>,
    pub required_specs: BTreeSet<FontSpecRequest>,
    pub spec_char_locations:
        BTreeMap<FontSpecRequest, BTreeMap<char, BTreeMap<PathBuf, BTreeSet<usize>>>>,
    pub file_warnings: BTreeMap<PathBuf, Vec<SubtitleWarning>>,
}

#[derive(Debug, Clone)]
struct StyleFontDef {
    font_name: String,
    is_vertical: bool,
    weight: WeightRequest,
    is_italic: bool,
    encoding: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InlineFontState {
    font_name: String,
    is_vertical: bool,
    weight: WeightRequest,
    is_italic: bool,
    encoding: u16,
    is_from_style_or_reset: bool,
}

impl InlineFontState {
    fn from_style(style: &StyleFontDef) -> Self {
        Self {
            font_name: style.font_name.clone(),
            is_vertical: style.is_vertical,
            weight: style.weight,
            is_italic: style.is_italic,
            encoding: style.encoding,
            is_from_style_or_reset: true,
        }
    }
}

pub fn analyze_ass_text_with_options(
    text: &str,
    options: SubtitleAnalyzeOptions,
) -> SubtitleFontUsage {
    let document = ass::parse_ass(text);
    let mut usage = SubtitleFontUsage {
        warnings: document.syntax_warnings,
        ..SubtitleFontUsage::default()
    };

    for (line, mapping) in &document.subset_comments {
        usage.warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::SubsetComment,
            line: Some(*line),
            item: "Font Subset".to_owned(),
            message: format!("Subtitle contains subsetted font mapping: {mapping}"),
        });
    }

    if document.has_embedded_fonts_section {
        let detail = if document.embedded_fonts.is_empty() {
            "Subtitle contains an embedded [Fonts] section".to_owned()
        } else {
            let names = document
                .embedded_fonts
                .iter()
                .map(|(_, n)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Subtitle contains embedded [Fonts] section ({names}); external library lookup may not match embedded names"
            )
        };
        usage.warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::EmbeddedSection,
            line: document.embedded_fonts.first().map(|(l, _)| *l),
            item: "[Fonts]".to_owned(),
            message: detail,
        });
    }

    for (present, section_name) in [
        (document.has_script_info_section, "[Script Info]"),
        (document.has_v4_plus_styles_section, "[V4+ Styles]"),
        (document.has_events_section, "[Events]"),
    ] {
        if !present {
            usage.warnings.push(SubtitleWarning {
                kind: SubtitleWarningKind::MissingSection,
                line: None,
                item: section_name.to_owned(),
                message: format!("Subtitle is missing required {section_name} section"),
            });
        }
    }

    for (line, section_name) in &document.extra_sections {
        let display_section = format!("[{section_name}]");
        usage.warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::ExtraSection,
            line: Some(*line),
            item: display_section.clone(),
            message: format!(
                "Subtitle contains extra section '{display_section}' outside [Script Info], [V4+ Styles], and [Events]"
            ),
        });
    }

    let mut style_defs = BTreeMap::<String, StyleFontDef>::new();

    for style in document.styles {
        let Some((font_name, is_vertical)) = parse_ass_font_name(&style.font_name) else {
            continue;
        };

        let canonical = insert_or_get_norm_font(&mut usage.declared_fonts, &font_name);
        style_defs.insert(
            style_key(&style.name),
            StyleFontDef {
                font_name: canonical,
                is_vertical,
                weight: style.weight,
                is_italic: style.is_italic,
                encoding: style.encoding,
            },
        );
    }

    let mut missing_style_lines: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut context_map: BTreeMap<(String, bool, u16, bool), FontUsageContext> = BTreeMap::new();

    for dialogue in document.dialogues {
        if options.skip_zero_duration
            && let (Some(start), Some(end)) = (&dialogue.start, &dialogue.end)
            && start == end
        {
            continue;
        }

        analyze_dialogue_line(
            &dialogue,
            document.wrap_style,
            &style_defs,
            &mut usage,
            &mut missing_style_lines,
            &mut context_map,
        );
    }

    for (missing_style, lines) in missing_style_lines {
        let first_line = lines.iter().next().copied();
        let line_summary = format_line_list(&lines, 6);
        usage.warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::UndefinedStyle,
            line: first_line,
            item: missing_style.clone(),
            message: format!(
                "Style '{missing_style}' is not defined in [V4+ Styles] (fell back to Default; {line_summary})"
            ),
        });
    }

    usage.used_contexts = context_map.into_values().collect();
    for ctx in &usage.used_contexts {
        usage
            .warnings
            .extend(evaluate_font_compatibility(ctx, None));
    }

    usage.declared_but_unused_fonts =
        declared_but_unused_fonts(&usage.declared_fonts, &usage.required_fonts);

    usage
}

pub fn analyze_subtitle_fonts_with_options(
    path: &Path,
    options: SubtitleAnalyzeOptions,
) -> Result<SubtitleFontUsage> {
    let text = encoding::read_subtitle_text(path)?;
    Ok(analyze_ass_text_with_options(&text, options))
}

pub fn analyze_subtitle_font_report_with_options(
    paths: &[PathBuf],
    options: SubtitleAnalyzeOptions,
) -> Result<SubtitleFontReport> {
    let mut report = SubtitleFontReport::default();
    let mut canonical_names = BTreeMap::<String, String>::new();

    for path in paths {
        match analyze_subtitle_fonts_with_options(path, options) {
            Ok(usage) => {
                extend_norm_font(&mut report.declared_fonts, &usage.declared_fonts);
                extend_norm_font(&mut report.required_fonts, &usage.required_fonts);
                extend_norm_font(&mut report.inline_fonts, &usage.inline_fonts);
                extend_ci(&mut report.missing_styles, &usage.missing_styles);

                for spec in &usage.required_specs {
                    let norm = normalize_font_name(&spec.font_name);
                    let canon_name = canonical_names
                        .entry(norm)
                        .or_insert_with(|| spec.font_name.clone())
                        .clone();
                    let canon_spec = FontSpecRequest {
                        font_name: canon_name,
                        weight: spec.weight,
                        is_italic: spec.is_italic,
                    };
                    report.required_specs.insert(canon_spec.clone());

                    if let Some(char_map) = usage.spec_chars.get(spec) {
                        let target_char_map =
                            report.spec_char_locations.entry(canon_spec).or_default();
                        for (&ch, lines) in char_map {
                            target_char_map
                                .entry(ch)
                                .or_default()
                                .entry(path.clone())
                                .or_default()
                                .extend(lines.iter().copied());
                        }
                    }
                }

                if !usage.warnings.is_empty() {
                    report
                        .file_warnings
                        .insert(path.clone(), usage.warnings.clone());
                }

                report.files.insert(path.clone(), usage);
            }
            Err(error) => report.failed_files.push(SubtitleFileError {
                path: path.clone(),
                error: format!("{error:#}"),
            }),
        }
    }

    if report.files.is_empty() && !report.failed_files.is_empty() {
        let details = report
            .failed_files
            .iter()
            .map(|failure| format!("{}: {}", failure.path.display(), failure.error))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("failed to analyze any subtitle file:\n{details}");
    }

    report.declared_but_unused_fonts =
        declared_but_unused_fonts(&report.declared_fonts, &report.required_fonts);

    Ok(report)
}

fn analyze_dialogue_line(
    dialogue: &AssDialogue,
    script_wrap_style: u8,
    style_defs: &BTreeMap<String, StyleFontDef>,
    usage: &mut SubtitleFontUsage,
    missing_style_lines: &mut BTreeMap<String, BTreeSet<usize>>,
    context_map: &mut BTreeMap<(String, bool, u16, bool), FontUsageContext>,
) {
    if has_srt_override_residue(&dialogue.text) {
        usage.warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::TagResidue,
            line: Some(dialogue.line),
            item: "SRT/HTML Tags".to_owned(),
            message: "Dialogue contains SRT/HTML tag residue ('<b>', '<i>', or ' face=')"
                .to_owned(),
        });
    }

    let base_style = resolve_style_ref(
        &dialogue.style,
        dialogue.line,
        style_defs,
        usage,
        missing_style_lines,
    );

    let mut cur_state = base_style.map(InlineFontState::from_style);
    let mut pending_transforms = Vec::<InlineFontState>::new();
    let mut drawing_level = 0u32;
    let mut wrap_style = script_wrap_style;
    let mut reported_fullwidth_tag = false;
    let mut reported_bad_fe = false;

    let mut remaining = dialogue.text.as_str();
    loop {
        let next_brace = find_complete_override_block(remaining);
        let text_slice = match next_brace {
            Some((open_idx, _)) => &remaining[..open_idx],
            None => remaining,
        };

        if !text_slice.is_empty() && drawing_level == 0 {
            let rendered = decode_ass_text_escapes(text_slice, wrap_style);
            if !rendered.is_empty() {
                if let Some(state) = &cur_state {
                    confirm_state_usage(state, &rendered, dialogue.line, usage, context_map);
                }
                for anim_state in &pending_transforms {
                    if cur_state.as_ref() != Some(anim_state) {
                        confirm_state_usage(
                            anim_state,
                            &rendered,
                            dialogue.line,
                            usage,
                            context_map,
                        );
                    }
                }
            }
        }

        let Some((open_idx, close_idx)) = next_brace else {
            break;
        };

        let block = &remaining[open_idx + 1..close_idx];
        if !reported_fullwidth_tag && has_non_ascii_in_override_block(block) {
            reported_fullwidth_tag = true;
            usage.warnings.push(SubtitleWarning {
                kind: SubtitleWarningKind::TagResidue,
                line: Some(dialogue.line),
                item: "Override Block".to_owned(),
                message: "Override block '{...}' contains non-ASCII / full-width characters outside \\fn and \\r".to_owned(),
            });
        }

        apply_override_block(
            block,
            dialogue.line,
            true,
            base_style,
            style_defs,
            &mut cur_state,
            &mut pending_transforms,
            &mut drawing_level,
            &mut wrap_style,
            &mut reported_bad_fe,
            usage,
            missing_style_lines,
        );

        remaining = &remaining[close_idx + 1..];
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_override_block(
    block: &str,
    line_no: usize,
    is_top_level: bool,
    base_style: Option<&StyleFontDef>,
    style_defs: &BTreeMap<String, StyleFontDef>,
    cur_state: &mut Option<InlineFontState>,
    pending_transforms: &mut Vec<InlineFontState>,
    drawing_level: &mut u32,
    wrap_style: &mut u8,
    reported_bad_fe: &mut bool,
    usage: &mut SubtitleFontUsage,
    missing_style_lines: &mut BTreeMap<String, BTreeSet<usize>>,
) {
    let mut index = 0usize;

    while let Some(command_offset) = block[index..].find('\\') {
        index += command_offset + 1;
        let rest = &block[index..];
        let command = rest.trim_start();
        index += rest.len() - command.len();

        if let Some((inner, consumed)) = parse_transform_block(command) {
            if let Some(first_slash) = inner.find('\\') {
                let mut anim_state = cur_state.clone();
                let mut dummy_transforms = Vec::new();
                let mut dummy_drawing = *drawing_level;
                let mut dummy_wrap = *wrap_style;
                apply_override_block(
                    &inner[first_slash..],
                    line_no,
                    false,
                    base_style,
                    style_defs,
                    &mut anim_state,
                    &mut dummy_transforms,
                    &mut dummy_drawing,
                    &mut dummy_wrap,
                    reported_bad_fe,
                    usage,
                    missing_style_lines,
                );
                if let Some(anim) = anim_state
                    && cur_state.as_ref() != Some(&anim)
                    && !pending_transforms.contains(&anim)
                {
                    pending_transforms.push(anim);
                }
                for nested in dummy_transforms {
                    if cur_state.as_ref() != Some(&nested) && !pending_transforms.contains(&nested)
                    {
                        pending_transforms.push(nested);
                    }
                }
            }
            index += consumed;
            continue;
        }

        if starts_with_ci(command, "fn") {
            let (raw_arg, consumed) = read_command_argument(&command[2..]);
            let trimmed = raw_arg.trim();
            if trimmed.is_empty() || trimmed == "0" {
                // Reset font_name & vertical flag back to dialogue base style (VSFilter behavior)
                if let Some(base) = base_style {
                    let state = cur_state.get_or_insert_with(|| InlineFontState::from_style(base));
                    state.font_name = base.font_name.clone();
                    state.is_vertical = base.is_vertical;
                    state.is_from_style_or_reset = true;
                    if is_top_level {
                        for anim in pending_transforms.iter_mut() {
                            anim.font_name = base.font_name.clone();
                            anim.is_vertical = base.is_vertical;
                            anim.is_from_style_or_reset = true;
                        }
                        dedup_pending_transforms(pending_transforms, cur_state.as_ref());
                    }
                } else {
                    *cur_state = None;
                    if is_top_level {
                        pending_transforms.clear();
                    }
                }
            } else if trimmed == "@"
                || trimmed
                    .strip_prefix('@')
                    .is_some_and(|s| s.trim().is_empty())
            {
                usage.warnings.push(SubtitleWarning {
                    kind: SubtitleWarningKind::AssSyntax,
                    line: Some(line_no),
                    item: "\\fn".to_owned(),
                    message: format!("Illegal isolated '@' in \\fn tag: \\fn{trimmed}"),
                });
            } else if let Some((font_name, is_vertical)) = parse_ass_font_name(trimmed) {
                let canonical = canonicalize_font_name(&usage.declared_fonts, &font_name);
                match cur_state {
                    Some(state) => {
                        state.font_name = canonical.clone();
                        state.is_vertical = is_vertical;
                        state.is_from_style_or_reset = false;
                    }
                    None => {
                        *cur_state = Some(InlineFontState {
                            font_name: canonical.clone(),
                            is_vertical,
                            weight: base_style.map(|b| b.weight).unwrap_or_default(),
                            is_italic: base_style.is_some_and(|b| b.is_italic),
                            encoding: base_style.map(|b| b.encoding).unwrap_or(1),
                            is_from_style_or_reset: false,
                        });
                    }
                }
                if is_top_level {
                    for anim in pending_transforms.iter_mut() {
                        anim.font_name = canonical.clone();
                        anim.is_vertical = is_vertical;
                        anim.is_from_style_or_reset = false;
                    }
                    dedup_pending_transforms(pending_transforms, cur_state.as_ref());
                }
            }
            index += 2 + consumed;
            continue;
        }

        if let Some((fe_arg, consumed)) = parse_fe_command(command) {
            let trimmed = fe_arg.trim();
            if trimmed.is_empty() || trimmed == "0" {
                if let Some(base) = base_style {
                    if let Some(state) = cur_state.as_mut() {
                        state.encoding = base.encoding;
                    }
                    if is_top_level {
                        for anim in pending_transforms.iter_mut() {
                            anim.encoding = base.encoding;
                        }
                        dedup_pending_transforms(pending_transforms, cur_state.as_ref());
                    }
                }
            } else if let Ok(enc) = trimmed.parse::<i32>()
                && is_valid_ass_encoding(enc)
            {
                let enc_u16 = enc as u16;
                if let Some(state) = cur_state.as_mut() {
                    state.encoding = enc_u16;
                }
                if is_top_level {
                    for anim in pending_transforms.iter_mut() {
                        anim.encoding = enc_u16;
                    }
                    dedup_pending_transforms(pending_transforms, cur_state.as_ref());
                }
            } else if !*reported_bad_fe {
                *reported_bad_fe = true;
                usage.warnings.push(SubtitleWarning {
                    kind: SubtitleWarningKind::AssSyntax,
                    line: Some(line_no),
                    item: format!("\\fe{trimmed}"),
                    message: format!("Illegal \\fe charset setting '{trimmed}'"),
                });
            }
            index += consumed;
            continue;
        }

        if let Some((p_level, consumed)) = parse_p_command(command) {
            *drawing_level = p_level;
            index += consumed;
            continue;
        }

        if let Some((q_val, consumed)) = parse_q_command(command) {
            *wrap_style = q_val;
            index += consumed;
            continue;
        }

        if let Some((weight_opt, consumed)) = parse_b_command(command) {
            let next_weight = weight_opt.unwrap_or_else(|| {
                base_style
                    .map(|b| b.weight)
                    .unwrap_or(WeightRequest::Regular)
            });
            if let Some(state) = cur_state.as_mut() {
                state.weight = next_weight;
            }
            if is_top_level {
                for anim in pending_transforms.iter_mut() {
                    anim.weight = next_weight;
                }
                dedup_pending_transforms(pending_transforms, cur_state.as_ref());
            }
            index += consumed;
            continue;
        }

        if let Some((italic_opt, consumed)) = parse_i_command(command) {
            let next_italic = italic_opt.unwrap_or_else(|| base_style.is_some_and(|b| b.is_italic));
            if let Some(state) = cur_state.as_mut() {
                state.is_italic = next_italic;
            }
            if is_top_level {
                for anim in pending_transforms.iter_mut() {
                    anim.is_italic = next_italic;
                }
                dedup_pending_transforms(pending_transforms, cur_state.as_ref());
            }
            index += consumed;
            continue;
        }

        if starts_with_ci(command, "r") {
            let (style_arg, consumed) = read_command_argument(&command[1..]);
            let trimmed = style_arg.trim();
            if trimmed.is_empty() {
                *cur_state = base_style.map(InlineFontState::from_style);
                pending_transforms.clear();
            } else if style_defs.contains_key(&style_key(trimmed)) || !is_vsfiltermod_r_tag(trimmed)
            {
                let resolved =
                    resolve_style_ref(trimmed, line_no, style_defs, usage, missing_style_lines)
                        .or(base_style);
                *cur_state = resolved.map(InlineFontState::from_style);
                pending_transforms.clear();
            }
            index += 1 + consumed;
            continue;
        }
    }
}

fn dedup_pending_transforms(
    pending_transforms: &mut Vec<InlineFontState>,
    cur_state: Option<&InlineFontState>,
) {
    let mut unique = Vec::with_capacity(pending_transforms.len());
    for state in pending_transforms.drain(..) {
        if cur_state != Some(&state) && !unique.contains(&state) {
            unique.push(state);
        }
    }
    *pending_transforms = unique;
}

fn confirm_state_usage(
    state: &InlineFontState,
    rendered_text: &str,
    line_no: usize,
    usage: &mut SubtitleFontUsage,
    context_map: &mut BTreeMap<(String, bool, u16, bool), FontUsageContext>,
) {
    let canonical_font = insert_or_get_norm_font(&mut usage.required_fonts, &state.font_name);
    if !state.is_from_style_or_reset {
        insert_norm_font(&mut usage.inline_fonts, canonical_font.clone());
    }

    let spec = FontSpecRequest {
        font_name: canonical_font.clone(),
        weight: state.weight,
        is_italic: state.is_italic,
    };
    usage.required_specs.insert(spec.clone());

    let norm_key = normalize_font_name(&canonical_font);
    context_map
        .entry((
            norm_key,
            state.is_vertical,
            state.encoding,
            state.is_from_style_or_reset,
        ))
        .or_insert_with(|| FontUsageContext {
            font_name: canonical_font.clone(),
            is_vertical: state.is_vertical,
            encoding: state.encoding,
            is_from_style_or_reset: state.is_from_style_or_reset,
            first_line: line_no,
        });

    let char_entries = usage.spec_chars.entry(spec).or_default();
    for ch in rendered_text.chars() {
        if !ch.is_whitespace() {
            char_entries.entry(ch).or_default().insert(line_no);
        }
    }
}

fn resolve_style_ref<'a>(
    raw_style_name: &str,
    line_no: usize,
    style_defs: &'a BTreeMap<String, StyleFontDef>,
    usage: &mut SubtitleFontUsage,
    missing_style_lines: &mut BTreeMap<String, BTreeSet<usize>>,
) -> Option<&'a StyleFontDef> {
    let trimmed = raw_style_name.trim();
    if trimmed.is_empty() {
        return None;
    }

    let key = style_key(trimmed);
    if let Some(def) = style_defs.get(&key) {
        return Some(def);
    }

    insert_ci(&mut usage.missing_styles, trimmed.to_owned());
    let canonical_missing = usage
        .missing_styles
        .iter()
        .find(|s| s.eq_ignore_ascii_case(trimmed))
        .cloned()
        .unwrap_or_else(|| trimmed.to_owned());
    missing_style_lines
        .entry(canonical_missing)
        .or_default()
        .insert(line_no);

    style_defs.get("default")
}

fn find_complete_override_block(text: &str) -> Option<(usize, usize)> {
    let mut search_from = 0usize;
    while let Some(rel_open) = text[search_from..].find('{') {
        let open = search_from + rel_open;
        if text[..open].ends_with('\\') {
            search_from = open + 1;
            continue;
        }
        let close_rel = text[open + 1..].find('}')?;
        return Some((open, open + 1 + close_rel));
    }
    None
}

fn decode_ass_text_escapes(segment: &str, wrap_style: u8) -> String {
    if !segment.contains('\\') {
        return segment.to_owned();
    }

    let mut out = String::with_capacity(segment.len());
    let mut chars = segment.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('N') => {
                    chars.next();
                }
                Some('n') => {
                    chars.next();
                    if wrap_style != 2 {
                        out.push(' ');
                    }
                }
                Some('h') => {
                    chars.next();
                    out.push('\u{00A0}');
                }
                Some('{') => {
                    chars.next();
                    out.push('{');
                }
                Some('}') => {
                    chars.next();
                    out.push('}');
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn has_srt_override_residue(text: &str) -> bool {
    contains_ci_ascii(text, " face=")
        || contains_ci_ascii(text, "<b>")
        || contains_ci_ascii(text, "<i>")
}

fn has_non_ascii_in_override_block(block: &str) -> bool {
    let Some(first_slash) = block.find('\\') else {
        // Pure comment block `{comment without backslash}` is legal in Aegisub/ASS.
        return false;
    };
    let stripped = strip_text_bearing_tags(&block[first_slash..]);
    !stripped.is_ascii()
}

fn strip_text_bearing_tags(tags: &str) -> String {
    let mut out = String::with_capacity(tags.len());
    let mut idx = 0usize;

    while let Some(rel_slash) = tags[idx..].find('\\') {
        out.push_str(&tags[idx..idx + rel_slash]);
        idx += rel_slash + 1;
        let rest = &tags[idx..];
        let trimmed = rest.trim_start();
        let ws_len = rest.len() - trimmed.len();
        idx += ws_len;

        if let Some((inner, consumed)) = parse_transform_block(trimmed) {
            out.push_str("\\t(");
            out.push_str(&strip_text_bearing_tags(inner));
            out.push(')');
            idx += consumed;
            continue;
        }

        if starts_with_ci(trimmed, "fn") {
            let (_, consumed) = read_command_argument(&trimmed[2..]);
            out.push_str("\\fn");
            idx += 2 + consumed;
            continue;
        }

        if starts_with_ci(trimmed, "r") && !is_vsfiltermod_r_tag(trimmed[1..].trim()) {
            let (_, consumed) = read_command_argument(&trimmed[1..]);
            out.push_str("\\r");
            idx += 1 + consumed;
            continue;
        }

        out.push('\\');
    }

    out.push_str(&tags[idx..]);
    out
}

fn parse_fe_command(command: &str) -> Option<(&str, usize)> {
    let rest = strip_prefix_ci(command, "fe")?;
    let (arg, consumed) = read_command_argument(rest);
    Some((arg, 2 + consumed))
}

fn parse_p_command(command: &str) -> Option<(u32, usize)> {
    let first = command.chars().next()?;
    if !matches!(first, 'p' | 'P') {
        return None;
    }
    let (arg, consumed) = read_command_argument(&command[1..]);
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        return Some((0, 1 + consumed));
    }
    if trimmed.chars().all(|ch| ch.is_ascii_digit())
        && let Ok(level) = trimmed.parse::<u32>()
    {
        return Some((level, 1 + consumed));
    }
    None
}

fn parse_q_command(command: &str) -> Option<(u8, usize)> {
    let first = command.chars().next()?;
    if !matches!(first, 'q' | 'Q') {
        return None;
    }
    let (arg, consumed) = read_command_argument(&command[1..]);
    let trimmed = arg.trim();
    if let Ok(q) = trimmed.parse::<u8>()
        && q <= 3
    {
        return Some((q, 1 + consumed));
    }
    None
}

fn parse_b_command(command: &str) -> Option<(Option<WeightRequest>, usize)> {
    let first = command.chars().next()?;
    if !matches!(first, 'b' | 'B') {
        return None;
    }
    // Avoid matching \bord, \blur, \be
    if command[1..]
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic())
    {
        return None;
    }
    let (arg, consumed) = read_command_argument(&command[1..]);
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        return Some((None, 1 + consumed));
    }
    let num_len = trimmed
        .chars()
        .enumerate()
        .take_while(|&(i, ch)| ch.is_ascii_digit() || (i == 0 && (ch == '-' || ch == '+')))
        .map(|(_, ch)| ch.len_utf8())
        .sum::<usize>();
    if num_len == 0 {
        return None;
    }
    let val = trimmed[..num_len].parse::<i32>().ok()?;
    let req = match val {
        0 => WeightRequest::Regular,
        1 | -1 => WeightRequest::Bold,
        w if (2..=1000).contains(&w) => WeightRequest::Numeric(w as u16),
        _ => return Some((None, 1 + consumed)),
    };
    Some((Some(req), 1 + consumed))
}

fn parse_i_command(command: &str) -> Option<(Option<bool>, usize)> {
    let first = command.chars().next()?;
    if !matches!(first, 'i' | 'I') {
        return None;
    }
    // Avoid matching \iclip
    if command[1..]
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic())
    {
        return None;
    }
    let (arg, consumed) = read_command_argument(&command[1..]);
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        return Some((None, 1 + consumed));
    }
    let digits_len = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '-')
        .map(char::len_utf8)
        .sum::<usize>();
    if digits_len == 0 {
        return None;
    }
    match trimmed[..digits_len].parse::<i32>().ok()? {
        0 => Some((Some(false), 1 + consumed)),
        1 | -1 => Some((Some(true), 1 + consumed)),
        _ => Some((None, 1 + consumed)),
    }
}

fn parse_transform_block(command: &str) -> Option<(&str, usize)> {
    let mut chars = command.char_indices();
    let (_, first) = chars.next()?;
    if !matches!(first, 't' | 'T') {
        return None;
    }

    let mut open_paren_index = None;
    for (idx, ch) in &mut chars {
        if ch == '(' {
            open_paren_index = Some(idx);
            break;
        }
        if !ch.is_whitespace() {
            return None;
        }
    }

    let open_paren = open_paren_index?;
    let content_start = open_paren + 1;
    let mut depth = 1usize;

    for (offset, ch) in command[content_start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let inner_end = content_start + offset;
                    return Some((&command[content_start..inner_end], inner_end + 1));
                }
            }
            _ => {}
        }
    }

    Some((&command[content_start..], command.len()))
}

fn is_vsfiltermod_r_tag(arg: &str) -> bool {
    for prefix in ["ndx", "ndy", "ndz", "nds", "nd"] {
        if let Some(rest) = strip_prefix_ci(arg, prefix) {
            let rest = rest.trim_start();
            return rest.is_empty()
                || rest.starts_with(|ch: char| {
                    ch.is_ascii_digit() || matches!(ch, '+' | '-' | '.' | '(')
                });
        }
    }

    false
}

fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let actual_prefix = value.get(..prefix.len())?;
    actual_prefix
        .eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

fn read_command_argument(value: &str) -> (&str, usize) {
    match value.find('\\') {
        Some(index) => (&value[..index], index),
        None => (value, value.len()),
    }
}

fn parse_ass_font_name(value: &str) -> Option<(String, bool)> {
    let value = value.trim();
    if let Some(stripped) = value.strip_prefix('@') {
        let cleaned = stripped.trim();
        (!cleaned.is_empty()).then(|| (cleaned.to_owned(), true))
    } else {
        (!value.is_empty()).then(|| (value.to_owned(), false))
    }
}

fn style_key(value: &str) -> String {
    value
        .trim()
        .trim_start_matches('*')
        .trim()
        .to_ascii_lowercase()
}

fn starts_with_ci(value: &str, prefix: &str) -> bool {
    let Some(actual_prefix) = value.get(..prefix.len()) else {
        return false;
    };

    actual_prefix.eq_ignore_ascii_case(prefix)
}

fn contains_ci_ascii(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn extend_norm_font(target: &mut BTreeSet<String>, source: &BTreeSet<String>) {
    for value in source {
        insert_norm_font(target, value.clone());
    }
}

fn extend_ci(target: &mut BTreeSet<String>, source: &BTreeSet<String>) {
    for value in source {
        insert_ci(target, value.clone());
    }
}

fn declared_but_unused_fonts(
    declared_fonts: &BTreeSet<String>,
    required_fonts: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut unused_fonts = BTreeSet::new();

    for font_name in declared_fonts {
        if !contains_norm_font(required_fonts, font_name) {
            insert_norm_font(&mut unused_fonts, font_name.clone());
        }
    }

    unused_fonts
}

fn canonicalize_font_name(existing_set: &BTreeSet<String>, candidate: &str) -> String {
    let candidate_norm = normalize_font_name(candidate);
    if !candidate_norm.is_empty()
        && let Some(existing) = existing_set
            .iter()
            .find(|item| normalize_font_name(item) == candidate_norm)
    {
        existing.clone()
    } else {
        candidate.to_owned()
    }
}

fn insert_or_get_norm_font(target: &mut BTreeSet<String>, value: &str) -> String {
    let value_norm = normalize_font_name(value);
    if !value_norm.is_empty()
        && let Some(existing) = target
            .iter()
            .find(|item| normalize_font_name(item) == value_norm)
    {
        existing.clone()
    } else if !value_norm.is_empty() {
        let owned = value.to_owned();
        target.insert(owned.clone());
        owned
    } else {
        value.to_owned()
    }
}

fn insert_norm_font(target: &mut BTreeSet<String>, value: String) {
    let value_norm = normalize_font_name(&value);
    if value_norm.is_empty() {
        return;
    }
    if !target
        .iter()
        .any(|existing| normalize_font_name(existing) == value_norm)
    {
        target.insert(value);
    }
}

fn contains_norm_font(values: &BTreeSet<String>, value: &str) -> bool {
    let value_norm = normalize_font_name(value);
    !value_norm.is_empty()
        && values
            .iter()
            .any(|existing| normalize_font_name(existing) == value_norm)
}

fn insert_ci(target: &mut BTreeSet<String>, value: String) {
    if !target
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&value))
    {
        target.insert(value);
    }
}

fn format_line_list(lines: &BTreeSet<usize>, limit: usize) -> String {
    let shown = lines
        .iter()
        .take(limit)
        .map(|l| format!("#{l}"))
        .collect::<Vec<_>>()
        .join(", ");
    if lines.len() > limit {
        format!("{shown}, ... (+{} more)", lines.len() - limit)
    } else {
        shown
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;

    fn analyze_ass_text(text: &str) -> SubtitleFontUsage {
        analyze_ass_text_with_options(text, SubtitleAnalyzeOptions::default())
    }

    fn analyze_subtitle_font_report(paths: &[PathBuf]) -> Result<SubtitleFontReport> {
        analyze_subtitle_font_report_with_options(paths, SubtitleAnalyzeOptions::default())
    }

    #[test]
    fn report_skips_unreadable_files() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let good = temp_dir.path().join("good.ass");
        fs::write(
            &good,
            concat!(
                "[V4+ Styles]\n",
                "Format: Name, Fontname\n",
                "Style: Default,Arial\n",
                "[Events]\n",
                "Format: Style, Text\n",
                "Dialogue: Default,hello\n",
            ),
        )?;
        let missing = temp_dir.path().join("missing.ass");

        let report = analyze_subtitle_font_report(&[good.clone(), missing.clone()])?;

        assert_eq!(report.files.len(), 1);
        assert!(report.files.contains_key(&good));
        assert_eq!(report.failed_files.len(), 1);
        assert_eq!(report.failed_files[0].path, missing);
        assert!(report.required_fonts.contains("Arial"));
        Ok(())
    }

    #[test]
    fn report_fails_only_when_every_file_is_unreadable() {
        let missing = PathBuf::from("definitely-missing.ass");

        let error = analyze_subtitle_font_report(&[missing]).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("failed to analyze any subtitle file")
        );
    }

    #[test]
    fn override_tags_add_inline_fonts_and_style_resets() {
        let usage = analyze_ass_text(concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "Style: Alt,Times New Roman\n",
            "Style: Unused,Comic Sans MS\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,{\\fnFancy Font}Hello {\\rAlt}world {\\fn}again\n",
        ));

        assert!(usage.required_fonts.contains("Arial"));
        assert!(usage.required_fonts.contains("Fancy Font"));
        assert!(usage.required_fonts.contains("Times New Roman"));
        assert!(!usage.required_fonts.contains("Comic Sans MS"));
        assert!(usage.declared_but_unused_fonts.contains("Comic Sans MS"));
        assert!(usage.inline_fonts.contains("Fancy Font"));
        assert!(usage.missing_styles.is_empty());
    }

    #[test]
    fn unknown_style_falls_back_to_default_font_and_emits_warning() {
        let usage = analyze_ass_text(concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Missing,hello\n",
        ));

        assert!(usage.missing_styles.contains("Missing"));
        assert!(usage.required_fonts.contains("Arial"));
        assert!(usage.declared_but_unused_fonts.is_empty());
        assert!(
            usage
                .warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::UndefinedStyle && w.item == "Missing")
        );
    }

    #[test]
    fn transform_tags_strip_outer_parentheses_for_fn_and_r() {
        let usage = analyze_ass_text(concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "Style: Alt,Times New Roman\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,{\\t(0,500,\\fnFancy Sans)\\t(0,500,\\rAlt)}hi ",
            "{\\t(0,500,\\fnFont (Bold))}mid {\\fnTop (Regular)}end\n",
        ));

        assert!(usage.required_fonts.contains("Arial"));
        assert!(usage.required_fonts.contains("Fancy Sans"));
        assert!(usage.required_fonts.contains("Times New Roman"));
        assert!(usage.required_fonts.contains("Font (Bold)"));
        assert!(usage.required_fonts.contains("Top (Regular)"));
        assert!(usage.inline_fonts.contains("Fancy Sans"));
        assert!(usage.inline_fonts.contains("Font (Bold)"));
        assert!(usage.missing_styles.is_empty());
    }

    #[test]
    fn vsfiltermod_rnd_tags_do_not_report_missing_styles() {
        let usage = analyze_ass_text(concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "Style: nd10,CustomFont\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,{\\rnd10\\rndx-4\\rndz2.5\\rnd(3)}hello\n",
        ));

        assert!(usage.missing_styles.is_empty());
        assert!(usage.required_fonts.contains("CustomFont"));
    }

    #[test]
    fn leading_asterisk_in_style_names_matches_declared_style() {
        let usage = analyze_ass_text(concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: *Default,hello\n",
        ));

        assert!(usage.missing_styles.is_empty());
        assert!(usage.required_fonts.contains("Arial"));
    }

    #[test]
    fn lazy_state_machine_skips_fn0_drawing_zero_duration_and_overridden_styles() {
        let usage = analyze_ass_text(concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "Style: DrawOnly,Impact\n",
            "Style: EmptyOnly,Georgia\n",
            "Style: ZeroDur,Tahoma\n",
            "Style: OverriddenStyle,Courier New\n",
            "[Events]\n",
            "Format: Start, End, Style, Text\n",
            "Dialogue: 0:00:00.00,0:00:02.00,DrawOnly,{\\pos(100,200)\\p1}m 0 0 l 100 0 100 100 0 100{\\p0}\n",
            "Dialogue: 0:00:00.00,0:00:02.00,EmptyOnly,{\\fad(100,100)}\\N\n",
            "Dialogue: 0:00:05.00,0:00:05.00,ZeroDur,Invisible zero duration\n",
            "Dialogue: 0:00:02.00,0:00:04.00,OverriddenStyle,{\\fnSkipped\\fnRealInline}Hi{\\fn0}Back{\\fnTrailingUnused}\n",
        ));

        assert!(usage.required_fonts.contains("RealInline"));
        assert!(usage.required_fonts.contains("Courier New")); // restored by \fn0 before "Back"
        assert!(!usage.required_fonts.contains("0"));
        assert!(!usage.required_fonts.contains("Impact"));
        assert!(!usage.required_fonts.contains("Georgia"));
        assert!(!usage.required_fonts.contains("Tahoma"));
        assert!(!usage.required_fonts.contains("Skipped"));
        assert!(!usage.required_fonts.contains("TrailingUnused"));
        assert!(usage.declared_but_unused_fonts.contains("Impact"));
        assert!(usage.declared_but_unused_fonts.contains("Georgia"));
        assert!(usage.declared_but_unused_fonts.contains("Tahoma"));
    }

    #[test]
    fn detects_srt_residue_bad_fe_and_fullwidth_override_tags() {
        let usage = analyze_ass_text(concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,微软雅黑\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,<i>srt italic</i>\n",
            "Dialogue: Default,{\\fe999\\fn微软雅黑}ok tag\n",
            "Dialogue: Default,{\\pos（100，200）}bad fullwidth parens\n",
        ));

        assert!(
            usage
                .warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::TagResidue && w.line == Some(6))
        );
        assert!(
            usage
                .warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::AssSyntax && w.line == Some(7))
        );
        // Line 7 had Chinese in \fn微软雅黑, which MUST NOT trigger fullwidth override warning!
        assert!(
            !usage
                .warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::TagResidue && w.line == Some(7))
        );
        // Line 8 had fullwidth parens/comma in \pos（100，200）, which MUST trigger warning!
        assert!(
            usage
                .warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::TagResidue && w.line == Some(8))
        );
    }

    #[test]
    fn always_warns_extra_sections_including_v4_styles_and_separates_graphics() {
        let script = concat!(
            "[Script Info]\n",
            "Title: Test\n",
            "[Aegisub Project Garbage]\n",
            "Video File: sample.mkv\n",
            "[V4 Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Legacy,SimHei\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "[Graphics]\n",
            "filename: logo.png\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,Hello\n",
            "Dialogue: Legacy,World\n",
            "[Aegisub Extradata]\n",
            "Data: 1,a,b\n",
        );

        let usage = analyze_ass_text(script);
        assert!(usage.required_fonts.contains("Arial"));
        assert!(usage.required_fonts.contains("SimHei"));
        assert!(
            !usage
                .warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::EmbeddedSection)
        );
        let extra_items: Vec<_> = usage
            .warnings
            .iter()
            .filter(|w| w.kind == SubtitleWarningKind::ExtraSection)
            .map(|w| w.item.as_str())
            .collect();
        assert_eq!(
            extra_items,
            vec![
                "[Aegisub Project Garbage]",
                "[V4 Styles]",
                "[Graphics]",
                "[Aegisub Extradata]",
            ]
        );
        assert!(
            !usage
                .warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::MissingSection)
        );
    }

    #[test]
    fn always_warns_missing_core_sections() {
        let script = concat!(
            "Title: Missing Script Info\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,Hello\n",
        );

        let usage = analyze_ass_text(script);
        let missing_warnings: Vec<_> = usage
            .warnings
            .iter()
            .filter(|w| w.kind == SubtitleWarningKind::MissingSection)
            .collect();
        assert_eq!(missing_warnings.len(), 1);
        assert_eq!(missing_warnings[0].line, None);
        assert_eq!(missing_warnings[0].item, "[Script Info]");
    }

    #[test]
    fn transforms_persist_across_segments_and_evolve_with_top_level_tags_and_resets() {
        let usage = analyze_ass_text(concat!(
            "[Script Info]\n",
            "Title: Transform Evolution\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Bold, Italic\n",
            "Style: Default,Arial,0,0\n",
            "Style: Alt,Georgia,-1,1\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,{\\t(0,500,\\fnTitleFont)}A{\\fnEmojiFont}★\n",
            "Dialogue: Default,{\\t(0,500,\\b1)}X{\\fnSimSun}Y\n",
            "Dialogue: Default,{\\t(0,500,\\fnTitleFont)\\rAlt}W{\\r}Z\n",
        ));

        // TitleFont must cover 'A' but NOT '★' after top-level \fnEmojiFont overrides the font.
        let title_spec = FontSpecRequest {
            font_name: "TitleFont".to_owned(),
            weight: WeightRequest::Regular,
            is_italic: false,
        };
        assert!(usage.spec_chars[&title_spec].contains_key(&'A'));
        assert!(!usage.spec_chars[&title_spec].contains_key(&'★'));

        // \t(\b1) must evolve when top-level \fnSimSun switches font so SimSun gets both Regular and Bold 'Y'.
        let simsun_bold = FontSpecRequest {
            font_name: "SimSun".to_owned(),
            weight: WeightRequest::Bold,
            is_italic: false,
        };
        assert!(usage.spec_chars[&simsun_bold].contains_key(&'Y'));

        // \rAlt clears transforms and switches to Georgia Bold Italic, and empty \r restores line base style (Arial Regular).
        let georgia_bi = FontSpecRequest {
            font_name: "Georgia".to_owned(),
            weight: WeightRequest::Bold,
            is_italic: true,
        };
        assert!(usage.spec_chars[&georgia_bi].contains_key(&'W'));
        let arial_reg = FontSpecRequest {
            font_name: "Arial".to_owned(),
            weight: WeightRequest::Regular,
            is_italic: false,
        };
        assert!(usage.spec_chars[&arial_reg].contains_key(&'Z'));
    }

    #[test]
    fn handles_escaped_braces_non_numeric_fe_and_nfkc_font_dedup() {
        let usage = analyze_ass_text(concat!(
            "[Script Info]\n",
            "Title: Escapes\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,ＭＳ Ｐゴシック\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,\\{literal\\}{\\feUTF-8}{\\fnMS Pゴシック}text\n",
        ));

        assert_eq!(usage.declared_fonts.len(), 1);
        assert_eq!(usage.required_fonts.len(), 1);
        assert!(usage.declared_but_unused_fonts.is_empty());

        let spec = FontSpecRequest {
            font_name: "ＭＳ Ｐゴシック".to_owned(),
            weight: WeightRequest::Regular,
            is_italic: false,
        };
        assert!(usage.spec_chars[&spec].contains_key(&'{'));
        assert!(usage.spec_chars[&spec].contains_key(&'}'));
        assert!(
            usage
                .warnings
                .iter()
                .any(|w| { w.kind == SubtitleWarningKind::AssSyntax && w.item == "\\feUTF-8" })
        );
    }
}
