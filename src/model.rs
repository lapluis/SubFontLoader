use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WeightRequest {
    #[default]
    Regular,
    Bold,
    Numeric(u16),
}

impl WeightRequest {
    pub fn target_weight(self) -> u16 {
        match self {
            Self::Regular => 400,
            Self::Bold => 700,
            Self::Numeric(weight) => weight,
        }
    }

    pub fn is_bold_flag(self) -> bool {
        match self {
            Self::Regular => false,
            Self::Bold => true,
            Self::Numeric(weight) => weight >= 612,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Regular => "Regular (\\b0)".to_owned(),
            Self::Bold => "Bold (\\b1)".to_owned(),
            Self::Numeric(weight) => format!("Weight {weight} (\\b{weight})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontSpecRequest {
    pub font_name: String,
    pub weight: WeightRequest,
    pub is_italic: bool,
}

pub fn normalize_font_name(name: &str) -> String {
    let normalized = name
        .chars()
        .filter(|&ch| ch != '\0')
        .nfkc()
        .collect::<String>();
    let mut collapsed = String::new();
    let mut last_was_space = false;

    for ch in normalized.chars() {
        if ch.is_whitespace() {
            if !last_was_space && !collapsed.is_empty() {
                collapsed.push(' ');
                last_was_space = true;
            }
        } else {
            collapsed.push(ch);
            last_was_space = false;
        }
    }

    let lowered = collapsed.trim().to_lowercase();
    lowered
        .strip_prefix('@')
        .unwrap_or(&lowered)
        .trim_start()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::normalize_font_name;

    #[test]
    fn normalize_font_name_strips_embedded_nuls_and_fullwidth_at_prefix() {
        assert_eq!(normalize_font_name(" \0＠Ｆoo\0  Bar\0 "), "foo bar");
        assert_eq!(normalize_font_name("@\0SimHei\0"), "simhei");
    }
}
