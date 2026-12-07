#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubtitleWarningKind {
    UndefinedStyle,
    AssSyntax,
    TagResidue,
    SubsetComment,
    EmbeddedSection,
    MissingSection,
    ExtraSection,
    FontSuffixAntiPattern,
    FontCompatibility,
}

impl SubtitleWarningKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::UndefinedStyle => "Undefined Style",
            Self::AssSyntax => "ASS Syntax",
            Self::TagResidue => "Tag Residue",
            Self::SubsetComment => "Font Subset",
            Self::EmbeddedSection => "Embedded Fonts",
            Self::MissingSection => "Missing Section",
            Self::ExtraSection => "Extra Section",
            Self::FontSuffixAntiPattern => "Font Suffix",
            Self::FontCompatibility => "Font Compat",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SubtitleWarning {
    pub kind: SubtitleWarningKind,
    pub line: Option<usize>,
    pub item: String,
    pub message: String,
}

/// 19 valid Windows GDI font charset values recognized by VSFilter / ListAssFonts.
pub const VALID_ASS_ENCODINGS: &[u16] = &[
    0, 1, 2, 77, 128, 129, 130, 134, 136, 161, 162, 163, 177, 178, 186, 204, 222, 238, 255,
];

pub fn is_valid_ass_encoding(value: i32) -> bool {
    u16::try_from(value).is_ok_and(|enc| VALID_ASS_ENCODINGS.contains(&enc))
}
