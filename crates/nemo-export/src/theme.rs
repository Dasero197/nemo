use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ElementCategory, ExportError};

pub const MAX_THEME_TOML_BYTES: usize = 64 * 1024;

/// Thème de rendu Nemo, chargé depuis un fichier TOML sans exécuter de code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfTheme {
    pub theme: ThemeIdentity,
    #[serde(default)]
    pub page: PageTheme,
    #[serde(default)]
    pub typography: TypographyTheme,
    #[serde(default)]
    pub colors: ThemeColors,
    #[serde(default)]
    pub elements: BTreeMap<ElementCategory, ElementTheme>,
}

impl Default for PdfTheme {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().pdf.theme;
        Self {
            theme: ThemeIdentity { name: defaults.name.clone(), version: defaults.version },
            page: PageTheme::default(),
            typography: TypographyTheme::default(),
            colors: ThemeColors::default(),
            elements: BTreeMap::new(),
        }
    }
}

impl PdfTheme {
    /// Analyse et valide une configuration TOML avant tout rendu.
    pub fn from_toml(source: &str) -> Result<Self, ExportError> {
        if source.len() > MAX_THEME_TOML_BYTES {
            return Err(ExportError::InvalidTheme(format!(
                "le fichier dépasse la limite de {MAX_THEME_TOML_BYTES} octets"
            )));
        }
        let theme: Self = toml::from_str(source).map_err(|error| {
            ExportError::InvalidTheme(format!(
                "TOML illisible ({})",
                nemo_config::describe_toml_error(source, &error)
            ))
        })?;
        theme.validate()?;
        Ok(theme)
    }

    pub fn validate(&self) -> Result<(), ExportError> {
        if self.theme.version != 1
            || self.theme.name.is_empty()
            || self.theme.name.len() > 64
            || !self.theme.name.bytes().enumerate().all(|(index, byte)| {
                byte.is_ascii_alphanumeric() || (index > 0 && matches!(byte, b'-' | b'_'))
            })
        {
            return Err(ExportError::InvalidTheme("nom ou version du thème invalide".to_owned()));
        }

        for (field, value) in [
            ("page.margin_top", &self.page.margin_top),
            ("page.margin_bottom", &self.page.margin_bottom),
            ("page.margin_left", &self.page.margin_left),
            ("page.margin_right", &self.page.margin_right),
            ("typography.paragraph_spacing", &self.typography.paragraph_spacing),
        ] {
            validate_length(field, value, 0.5, 400.0)?;
        }
        let (mut page_width, mut page_height) = match self.page.size {
            PaperSize::A4 => (210.0 * 72.0 / 25.4, 297.0 * 72.0 / 25.4),
            PaperSize::A5 => (148.0 * 72.0 / 25.4, 210.0 * 72.0 / 25.4),
            PaperSize::Letter => (8.5 * 72.0, 11.0 * 72.0),
        };
        if matches!(self.page.orientation, PageOrientation::Landscape) {
            std::mem::swap(&mut page_width, &mut page_height);
        }
        let left = parse_length_points(&self.page.margin_left)
            .ok_or_else(|| ExportError::InvalidTheme("page.margin_left invalide".to_owned()))?;
        let right = parse_length_points(&self.page.margin_right)
            .ok_or_else(|| ExportError::InvalidTheme("page.margin_right invalide".to_owned()))?;
        let top = parse_length_points(&self.page.margin_top)
            .ok_or_else(|| ExportError::InvalidTheme("page.margin_top invalide".to_owned()))?;
        let bottom = parse_length_points(&self.page.margin_bottom)
            .ok_or_else(|| ExportError::InvalidTheme("page.margin_bottom invalide".to_owned()))?;
        if left + right >= page_width || top + bottom >= page_height {
            return Err(ExportError::InvalidTheme(
                "les marges doivent laisser une surface de page positive".to_owned(),
            ));
        }
        for (field, value) in [
            ("typography.body_size", &self.typography.body_size),
            ("typography.heading_size", &self.typography.heading_size),
        ] {
            validate_length(field, value, 4.0, 72.0)?;
        }
        if !self.typography.line_spacing.is_finite()
            || !(1.0..=3.0).contains(&self.typography.line_spacing)
        {
            return Err(ExportError::InvalidTheme(
                "typography.line_spacing doit être compris entre 1.0 et 3.0".to_owned(),
            ));
        }
        for (field, font) in [
            ("typography.body_font", &self.typography.body_font),
            ("typography.heading_font", &self.typography.heading_font),
        ] {
            if font.trim().is_empty()
                || font.chars().count() > 128
                || font.chars().any(char::is_control)
            {
                return Err(ExportError::InvalidTheme(format!("{field} invalide")));
            }
        }
        for (field, color) in [
            ("colors.text", &self.colors.text),
            ("colors.accent", &self.colors.accent),
            ("colors.border", &self.colors.border),
            ("colors.card", &self.colors.card),
        ] {
            if !is_hex_color(color) {
                return Err(ExportError::InvalidTheme(format!(
                    "{field} doit être une couleur hexadécimale #RRGGBB"
                )));
            }
        }
        for (category, element) in &self.elements {
            if !(1..=4).contains(&element.columns) {
                return Err(ExportError::InvalidTheme(format!(
                    "elements.{}.columns doit être compris entre 1 et 4",
                    category.as_str()
                )));
            }
            validate_length(
                &format!("elements.{}.spacing", category.as_str()),
                &element.spacing,
                0.5,
                100.0,
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeIdentity {
    pub name: String,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PageTheme {
    pub size: PaperSize,
    pub orientation: PageOrientation,
    pub margin_top: String,
    pub margin_bottom: String,
    pub margin_left: String,
    pub margin_right: String,
}

impl Default for PageTheme {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().pdf.theme.page;
        Self {
            size: match defaults.size.as_str() {
                "a4" => PaperSize::A4,
                "a5" => PaperSize::A5,
                "letter" => PaperSize::Letter,
                // Valeurs déjà refusées par la validation des defaults : repli sans panique.
                _ => PaperSize::A4,
            },
            orientation: match defaults.orientation.as_str() {
                "portrait" => PageOrientation::Portrait,
                "landscape" => PageOrientation::Landscape,
                _ => PageOrientation::Portrait,
            },
            margin_top: defaults.margin_top.clone(),
            margin_bottom: defaults.margin_bottom.clone(),
            margin_left: defaults.margin_left.clone(),
            margin_right: defaults.margin_right.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaperSize {
    A4,
    A5,
    Letter,
}

impl PaperSize {
    pub(crate) const fn dimensions(self) -> (&'static str, &'static str) {
        match self {
            Self::A4 => ("210mm", "297mm"),
            Self::A5 => ("148mm", "210mm"),
            Self::Letter => ("8.5in", "11in"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageOrientation {
    Portrait,
    Landscape,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TypographyTheme {
    pub body_font: String,
    pub heading_font: String,
    pub body_size: String,
    pub heading_size: String,
    pub line_spacing: f64,
    pub paragraph_spacing: String,
}

impl Default for TypographyTheme {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().pdf.theme.typography;
        Self {
            body_font: defaults.body_font.clone(),
            heading_font: defaults.heading_font.clone(),
            body_size: defaults.body_size.clone(),
            heading_size: defaults.heading_size.clone(),
            line_spacing: defaults.line_spacing,
            paragraph_spacing: defaults.paragraph_spacing.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeColors {
    pub text: String,
    pub accent: String,
    pub border: String,
    pub card: String,
}

impl Default for ThemeColors {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().pdf.theme.colors;
        Self {
            text: defaults.text.clone(),
            accent: defaults.accent.clone(),
            border: defaults.border.clone(),
            card: defaults.card.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ElementTheme {
    pub layout: ElementLayout,
    pub columns: u8,
    pub spacing: String,
}

impl Default for ElementTheme {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().pdf.theme.element_defaults;
        Self {
            layout: match defaults.layout.as_str() {
                "auto" => ElementLayout::Auto,
                "card" => ElementLayout::Card,
                "formula_block" => ElementLayout::FormulaBlock,
                "code_block" => ElementLayout::CodeBlock,
                // Valeur déjà refusée par la validation des defaults : repli sans panique.
                _ => ElementLayout::Auto,
            },
            columns: defaults.columns,
            spacing: defaults.spacing.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementLayout {
    Auto,
    Card,
    FormulaBlock,
    CodeBlock,
}

fn validate_length(field: &str, value: &str, min_pt: f64, max_pt: f64) -> Result<(), ExportError> {
    if parse_length_points(value).is_some_and(|points| (min_pt..=max_pt).contains(&points)) {
        return Ok(());
    }
    Err(ExportError::InvalidTheme(format!(
        "{field} doit être une longueur comprise entre {min_pt}pt et {max_pt}pt"
    )))
}

fn parse_length_points(value: &str) -> Option<f64> {
    if value.is_empty() || value.len() > 32 || value.trim() != value {
        return None;
    }
    let unit_start = value.find(|character: char| character.is_ascii_alphabetic())?;
    let number = value[..unit_start].parse::<f64>().ok()?;
    if !number.is_finite() {
        return None;
    }
    let factor = match &value[unit_start..] {
        "pt" => 1.0,
        "mm" => 72.0 / 25.4,
        "cm" => 72.0 / 2.54,
        "in" => 72.0,
        _ => return None,
    };
    Some(number * factor)
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn a_broken_theme_file_is_explained_in_french_on_one_line() {
        for (source, cause) in [
            ("[theme\nname = 1", "syntaxe TOML invalide"),
            ("[theme]\nname = 5\nversion = 1\n", "une valeur n'a pas le bon type"),
            ("inconnu = 1\n", "le champ `inconnu` est inconnu"),
        ] {
            let message = PdfTheme::from_toml(source).expect_err("thème refusé").to_string();
            assert!(message.contains("TOML illisible (ligne"), "{message}");
            assert!(message.contains(cause), "{message}");
            assert!(!message.contains("TOML parse error") && !message.contains('\n'), "{message}");
        }
    }

    #[test]
    fn default_theme_round_trips_as_toml() {
        let theme = PdfTheme::default();
        let serialized = toml::to_string(&theme).expect("sérialisation TOML");
        assert_eq!(PdfTheme::from_toml(&serialized).expect("thème valide"), theme);
    }

    #[test]
    fn theme_parses_documented_page_and_element_options() {
        let theme = PdfTheme::from_toml(
            r##"
                [theme]
                name = "academic"
                version = 1

                [page]
                size = "a4"
                orientation = "landscape"
                margin_top = "20mm"
                margin_bottom = "18mm"
                margin_left = "17mm"
                margin_right = "17mm"

                [typography]
                body_font = "Libertinus Serif"
                heading_font = "Libertinus Sans"
                body_size = "10.5pt"
                heading_size = "16pt"
                line_spacing = 1.25
                paragraph_spacing = "5pt"

                [elements.definition]
                layout = "card"
                columns = 2
                spacing = "8pt"
            "##,
        )
        .expect("thème valide");
        assert_eq!(theme.theme.name, "academic");
        assert_eq!(theme.page.orientation, PageOrientation::Landscape);
        assert_eq!(theme.elements[&ElementCategory::Definition].columns, 2);
    }

    #[test]
    fn theme_rejects_unsafe_lengths_colors_unknown_fields_and_versions() {
        for source in [
            r##"
                [theme]
                name = "bad"
                version = 1
                [page]
                margin_top = '1mm); #include "/etc/passwd"'
            "##,
            r##"
                [theme]
                name = "bad"
                version = 1
                [colors]
                accent = "#12zz00"
            "##,
            r#"
                [theme]
                name = "bad"
                version = 2
            "#,
            r#"
                [theme]
                name = "bad"
                version = 1
                unexpected = true
            "#,
        ] {
            assert!(PdfTheme::from_toml(source).is_err());
        }
        assert!(PdfTheme::from_toml(&" ".repeat(MAX_THEME_TOML_BYTES + 1)).is_err());
        let mut theme = PdfTheme::default();
        theme.page.margin_left = "400pt".to_owned();
        theme.page.margin_right = "400pt".to_owned();
        assert!(theme.validate().is_err());
    }
}
