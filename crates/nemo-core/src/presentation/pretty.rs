//! Renderer Pretty pour modèles de présentation structurés.

use std::fmt::Write;

use super::{
    BadgeTone, KeyValueGroup, PresentationBadge, PresentationList, PresentationModel,
    PresentationRenderer, PresentationSection, PresentationTable, PresentationTree, TreeNode,
};

/// Renderer Pretty produisant un rendu textuel soigné (avec ou sans couleurs ANSI).
#[derive(Debug, Clone)]
pub struct PrettyRenderer {
    pub color: bool,
    pub max_cell_chars: usize,
}

impl Default for PrettyRenderer {
    fn default() -> Self {
        Self {
            color: false,
            max_cell_chars: 36,
        }
    }
}

impl PrettyRenderer {
    pub fn new(color: bool) -> Self {
        Self {
            color,
            max_cell_chars: 36,
        }
    }

    pub fn with_max_cell_chars(mut self, max_chars: usize) -> Self {
        self.max_cell_chars = max_chars;
        self
    }

    fn style_badge(&self, badge: &PresentationBadge) -> String {
        let label = clean_text(&badge.label);
        if !self.color {
            return format!("[{label}]");
        }
        match badge.tone {
            BadgeTone::Success => format!("\x1b[32m[{label}]\x1b[0m"),
            BadgeTone::Warning => format!("\x1b[33m[{label}]\x1b[0m"),
            BadgeTone::Error => format!("\x1b[31m[{label}]\x1b[0m"),
            BadgeTone::Info => format!("\x1b[36m[{label}]\x1b[0m"),
            BadgeTone::Muted => format!("\x1b[90m[{label}]\x1b[0m"),
            BadgeTone::Default => format!("\x1b[1m[{label}]\x1b[0m"),
        }
    }

    fn style_heading(&self, text: &str) -> String {
        let text = clean_text(text);
        if self.color {
            format!("\x1b[1;34m{text}\x1b[0m")
        } else {
            text
        }
    }

    fn render_key_values(&self, group: &KeyValueGroup, out: &mut String) {
        if let Some(title) = &group.title {
            let _ = writeln!(out, "{}", self.style_heading(title));
        }
        let max_key_len = group
            .pairs
            .iter()
            .map(|p| p.key.chars().count())
            .max()
            .unwrap_or(0);

        for pair in &group.pairs {
            let key = clean_text(&pair.key);
            let val = clean_text(&pair.value);
            let padding = " ".repeat(max_key_len.saturating_sub(key.chars().count()));
            let styled_key = if self.color {
                format!("\x1b[1m{key}\x1b[0m")
            } else {
                key
            };

            if let Some(badge) = &pair.badge {
                let _ = writeln!(out, "{styled_key}{padding} : {val} {}", self.style_badge(badge));
            } else {
                let _ = writeln!(out, "{styled_key}{padding} : {val}");
            }
        }
    }

    fn render_table(&self, table: &PresentationTable, out: &mut String) {
        if table.headers.is_empty() && table.rows.is_empty() {
            return;
        }

        let num_cols = table.headers.len().max(
            table.rows.iter().map(|r| r.len()).max().unwrap_or(0)
        );
        let mut col_widths = vec![0; num_cols];

        for (i, h) in table.headers.iter().enumerate() {
            col_widths[i] = col_widths[i].max(h.chars().count());
        }

        for row in &table.rows {
            for (i, cell) in row.iter().enumerate() {
                if i < num_cols {
                    col_widths[i] = col_widths[i].max(truncate_cell(cell, self.max_cell_chars).chars().count());
                }
            }
        }

        // Render header
        if !table.headers.is_empty() {
            let mut header_line = String::new();
            for (i, h) in table.headers.iter().enumerate() {
                let width = col_widths[i];
                let pad = " ".repeat(width.saturating_sub(h.chars().count()));
                let styled = if self.color {
                    format!("\x1b[1m{h}\x1b[0m")
                } else {
                    h.clone()
                };
                header_line.push_str(&styled);
                header_line.push_str(&pad);
                if i + 1 < table.headers.len() {
                    header_line.push_str("   ");
                }
            }
            let _ = writeln!(out, "{header_line}");

            let mut sep_line = String::new();
            for (i, width) in col_widths.iter().enumerate() {
                sep_line.push_str(&"-".repeat(*width));
                if i + 1 < col_widths.len() {
                    sep_line.push_str("   ");
                }
            }
            let _ = writeln!(out, "{sep_line}");
        }

        // Render rows
        for row in &table.rows {
            let mut row_line = String::new();
            for (i, width) in col_widths.iter().enumerate().take(num_cols) {
                let cell = row.get(i).map(String::as_str).unwrap_or("");
                let truncated = truncate_cell(cell, self.max_cell_chars);
                let pad = " ".repeat(width.saturating_sub(truncated.chars().count()));
                let styled = if self.color && table.status_columns.contains(&i) {
                    style_status_word(&truncated)
                } else {
                    truncated
                };
                row_line.push_str(&styled);
                row_line.push_str(&pad);
                if i + 1 < num_cols {
                    row_line.push_str("   ");
                }
            }
            let _ = writeln!(out, "{row_line}");
        }
    }

    fn render_list(&self, list: &PresentationList, out: &mut String) {
        for (i, item) in list.items.iter().enumerate() {
            let clean = clean_text(item);
            if list.ordered {
                let _ = writeln!(out, "{}. {clean}", i + 1);
            } else {
                let bullet = if self.color { "\x1b[36m•\x1b[0m" } else { "•" };
                let _ = writeln!(out, "{bullet} {clean}");
            }
        }
    }

    fn render_tree_node(&self, node: &TreeNode, prefix: &str, is_last: bool, out: &mut String) {
        let connector = if is_last { "└── " } else { "├── " };
        let label = clean_text(&node.label);
        let badge_str = node.badge.as_ref().map(|b| format!(" {}", self.style_badge(b))).unwrap_or_default();
        let _ = writeln!(out, "{prefix}{connector}{label}{badge_str}");

        let child_prefix = format!("{}{}", prefix, if is_last { "    " } else { "│   " });
        for (i, child) in node.children.iter().enumerate() {
            let last_child = i + 1 == node.children.len();
            self.render_tree_node(child, &child_prefix, last_child, out);
        }
    }

    fn render_tree(&self, tree: &PresentationTree, out: &mut String) {
        for (i, root) in tree.root_nodes.iter().enumerate() {
            let is_last = i + 1 == tree.root_nodes.len();
            self.render_tree_node(root, "", is_last, out);
        }
    }
}

impl PresentationRenderer for PrettyRenderer {
    type Error = std::convert::Infallible;

    fn render(&self, model: &PresentationModel) -> Result<String, Self::Error> {
        let mut out = String::new();

        if let Some(title) = &model.title {
            let styled_title = self.style_heading(title);
            if let Some(badge) = &model.badge {
                let _ = writeln!(out, "{} {}", styled_title, self.style_badge(badge));
            } else {
                let _ = writeln!(out, "{styled_title}");
            }
            let _ = writeln!(out);
        }

        for (idx, section) in model.sections.iter().enumerate() {
            match section {
                PresentationSection::Heading(h) => {
                    if idx > 0 {
                        let _ = writeln!(out);
                    }
                    let _ = writeln!(out, "{}", self.style_heading(h));
                }
                PresentationSection::Paragraph(p) => {
                    let _ = writeln!(out, "{}", clean_text(p));
                }
                PresentationSection::KeyValues(kv) => {
                    self.render_key_values(kv, &mut out);
                }
                PresentationSection::Table(t) => {
                    self.render_table(t, &mut out);
                }
                PresentationSection::List(l) => {
                    self.render_list(l, &mut out);
                }
                PresentationSection::Tree(tr) => {
                    self.render_tree(tr, &mut out);
                }
                PresentationSection::RawJson(val) => {
                    if let Ok(pretty) = serde_json::to_string_pretty(val) {
                        let _ = writeln!(out, "{pretty}");
                    }
                }
            }
        }

        Ok(out)
    }
}

fn clean_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect()
}

fn truncate_cell(text: &str, max_chars: usize) -> String {
    let clean = clean_text(text);
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let mut s: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn style_status_word(word: &str) -> String {
    match word.to_lowercase().as_str() {
        "ok" | "succès" | "completed" | "active" | "valide" | "approved" | "terminé" => {
            format!("\x1b[32m{word}\x1b[0m")
        }
        "warning" | "pending" | "attente" | "en cours" | "suspended" => {
            format!("\x1b[33m{word}\x1b[0m")
        }
        "error" | "failed" | "abandoned" | "échec" | "rejected" | "archivé" | "invalide" => {
            format!("\x1b[31m{word}\x1b[0m")
        }
        _ => word.to_owned(),
    }
}
