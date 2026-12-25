//! Renderer Pretty pour modèles de présentation structurés.

use std::fmt::Write;

use super::{
    BadgeTone, KeyValueGroup, PresentationBadge, PresentationList, PresentationModel,
    PresentationPanel, PresentationRenderer, PresentationSection, PresentationTable,
    PresentationTree, TreeNode,
};

use super::width::{char_width, text_width};
use crate::{InteractionKind, InteractionRequest};

/// Renderer Pretty produisant un rendu textuel soigné (avec ou sans couleurs ANSI).
#[derive(Debug, Clone)]
pub struct PrettyRenderer {
    pub color: bool,
    pub max_cell_chars: usize,
    /// Largeur disponible (en caractères) pour une ligne de tableau, quand la sortie est un
    /// terminal dont on connaît la largeur. `None` : pas de limite (sortie redirigée).
    pub max_width: Option<usize>,
}

impl Default for PrettyRenderer {
    fn default() -> Self {
        Self { color: false, max_cell_chars: 36, max_width: None }
    }
}

impl PrettyRenderer {
    pub fn new(color: bool) -> Self {
        Self { color, max_cell_chars: 36, max_width: None }
    }

    pub fn with_max_cell_chars(mut self, max_chars: usize) -> Self {
        self.max_cell_chars = max_chars;
        self
    }

    /// Borne la largeur d'une ligne de tableau. Les colonnes les plus larges sont rétrécies
    /// (leurs cellules passent à la ligne) ; si même les colonnes réduites ne tiennent pas,
    /// chaque ligne s'affiche en fiche (une valeur par ligne).
    pub fn with_max_width(mut self, width: Option<usize>) -> Self {
        self.max_width = width.filter(|width| *width > 0);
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
        if self.color { format!("\x1b[1;34m{text}\x1b[0m") } else { text }
    }

    fn render_key_values(&self, group: &KeyValueGroup, out: &mut String) {
        if let Some(title) = &group.title {
            let _ = writeln!(out, "{}", self.style_heading(title));
        }
        let max_key_len = group.pairs.iter().map(|p| text_width(&p.key)).max().unwrap_or(0);

        for pair in &group.pairs {
            let key = clean_text(&pair.key);
            let val = clean_text(&pair.value);
            let padding = " ".repeat(max_key_len.saturating_sub(text_width(&key)));
            let styled_key = if self.color { format!("\x1b[1m{key}\x1b[0m") } else { key };

            if let Some(badge) = &pair.badge {
                let _ = writeln!(out, "{styled_key}{padding} : {val} {}", self.style_badge(badge));
            } else {
                let _ = writeln!(out, "{styled_key}{padding} : {val}");
            }
        }
    }

    /// Largeur sous laquelle une colonne ne descend pas : une colonne d'identifiants courts
    /// (aucune cellule ne contient d'espace, comme la référence d'un cours) garde sa largeur
    /// entière pour que la valeur reste copiable ; les autres vont jusqu'à
    /// [`MIN_COLUMN_WIDTH`].
    fn column_floors(&self, table: &PresentationTable, column_count: usize) -> Vec<usize> {
        (0..column_count)
            .map(|column| {
                let cells = table
                    .rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|value| clean_cell(value))
                    .collect::<Vec<_>>();
                let longest = cells.iter().map(|cell| text_width(cell)).max().unwrap_or(0);
                let single_tokens = !cells.is_empty()
                    && cells.iter().all(|cell| !cell.chars().any(char::is_whitespace));
                if single_tokens && longest <= MAX_PROTECTED_WIDTH {
                    longest.max(MIN_COLUMN_WIDTH)
                } else {
                    MIN_COLUMN_WIDTH
                }
            })
            .collect()
    }

    fn render_table(&self, table: &PresentationTable, out: &mut String) {
        let column_count =
            table.headers.len().max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
        if column_count == 0 {
            return;
        }
        let widths = (0..column_count)
            .map(|column| {
                let header_width = table
                    .headers
                    .get(column)
                    .map(|value| text_width(&clean_cell(value)))
                    .unwrap_or(0);
                table
                    .rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|value| text_width(&clean_cell(value)).min(self.max_cell_chars))
                    .fold(header_width.min(self.max_cell_chars), usize::max)
            })
            .collect::<Vec<_>>();
        let widths = match self.max_width {
            Some(budget) => {
                match fit_widths(widths, &self.column_floors(table, column_count), budget) {
                    Some(fitted) => fitted,
                    None => return self.render_cards(table, column_count, out),
                }
            }
            None => widths,
        };
        let border = table_border(&widths);
        out.push_str(&border);
        out.push('\n');
        let header_cells = (0..column_count)
            .map(|column| table.headers.get(column).map(String::as_str).unwrap_or(""))
            .collect::<Vec<_>>();
        out.push_str(&self.render_table_row(&header_cells, &widths, &[], true));
        out.push('\n');
        out.push_str(&border);
        out.push('\n');

        for row in &table.rows {
            let wrapped = (0..column_count)
                .map(|column| {
                    row.get(column)
                        .map(|value| wrap_cell(value, widths[column].max(1)))
                        .unwrap_or_else(|| vec![String::new()])
                })
                .collect::<Vec<_>>();
            let row_height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
            for line in 0..row_height {
                let cells = (0..column_count)
                    .map(|column| wrapped[column].get(line).map(String::as_str).unwrap_or(""))
                    .collect::<Vec<_>>();
                out.push_str(&self.render_table_row(&cells, &widths, &table.status_columns, false));
                out.push('\n');
            }
        }
        out.push_str(&border);
        out.push('\n');
    }

    /// Présentation « fiche » d'un tableau trop large pour le terminal : une valeur par
    /// ligne, les lignes séparées par une ligne vide.
    fn render_cards(&self, table: &PresentationTable, column_count: usize, out: &mut String) {
        let header_width = (0..column_count)
            .map(|column| table.headers.get(column).map_or(0, |name| text_width(&clean_cell(name))))
            .max()
            .unwrap_or(0);
        for (index, row) in table.rows.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            for column in 0..column_count {
                let name =
                    table.headers.get(column).map(|name| clean_cell(name)).unwrap_or_default();
                let padding = " ".repeat(header_width.saturating_sub(text_width(&name)));
                let raw = row.get(column).map(String::as_str).unwrap_or("");
                let value = clean_cell(raw);
                let value = if table.status_columns.contains(&column) {
                    style_status_word(&value, raw, self.color)
                } else {
                    value
                };
                let name = if self.color { format!("\x1b[1m{name}\x1b[0m") } else { name };
                let _ = writeln!(out, "{name}{padding} : {value}");
            }
        }
    }

    fn render_table_row(
        &self,
        cells: &[&str],
        widths: &[usize],
        status_columns: &[usize],
        header: bool,
    ) -> String {
        let mut output = String::from("|");
        for (column, width) in widths.iter().enumerate() {
            let raw = cells.get(column).copied().unwrap_or("");
            let clean = clean_cell(raw);
            let visible_width = text_width(&clean);
            let padding = width.saturating_sub(visible_width);
            let padded = format!(" {clean}{} |", " ".repeat(padding));
            let styled = if header && self.color {
                // Les en-têtes restent uniformément visibles, même pour les colonnes
                // dont les cellules de données utilisent un badge de statut.
                format!("\x1b[1;36m{padded}\x1b[0m")
            } else if status_columns.contains(&column) {
                style_status_word(&padded, raw, self.color)
            } else {
                padded
            };
            output.push_str(&styled);
        }
        output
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
        let badge_str =
            node.badge.as_ref().map(|b| format!(" {}", self.style_badge(b))).unwrap_or_default();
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

    fn render_interaction(&self, request: &InteractionRequest, out: &mut String) {
        let kind = match &request.kind {
            InteractionKind::Confirmation => "Confirmation",
            InteractionKind::Choice => "Choix",
            InteractionKind::Text => "Texte",
        };
        let _ = writeln!(out, "{}", self.style_heading(&format!("Interaction — {kind}")));
        let _ = writeln!(out, "{}", clean_text(&request.prompt));
        let _ = writeln!(out, "Référence : {}", clean_text(&request.id));
        for (index, option) in request.options.iter().enumerate() {
            let _ = writeln!(out, "  {}. {}", index + 1, clean_text(option));
        }
    }

    fn render_panel(&self, panel: &PresentationPanel, out: &mut String) {
        let title = self.style_heading(&panel.title);
        if let Some(badge) = &panel.badge {
            let _ = writeln!(out, "{} {}", title, self.style_badge(badge));
        } else {
            let _ = writeln!(out, "{title}");
        }

        for section in &panel.sections {
            let mut nested = String::new();
            let inner = Self {
                max_width: self.max_width.map(|width| width.saturating_sub(2).max(1)),
                ..self.clone()
            };
            inner.render_section(section, &mut nested);
            for line in nested.lines() {
                let _ = writeln!(out, "  {line}");
            }
        }
    }

    fn render_section(&self, section: &PresentationSection, out: &mut String) {
        match section {
            PresentationSection::Heading(heading) => {
                let _ = writeln!(out, "{}", self.style_heading(heading));
            }
            PresentationSection::Paragraph(paragraph) => {
                let _ = writeln!(out, "{}", clean_text(paragraph));
            }
            PresentationSection::KeyValues(group) => self.render_key_values(group, out),
            PresentationSection::Table(table) => self.render_table(table, out),
            PresentationSection::List(list) => self.render_list(list, out),
            PresentationSection::Tree(tree) => self.render_tree(tree, out),
            PresentationSection::Panel(panel) => self.render_panel(panel, out),
            PresentationSection::Interaction(request) => self.render_interaction(request, out),
            PresentationSection::RawJson(value) => {
                if let Ok(pretty) = serde_json::to_string_pretty(value) {
                    let _ = writeln!(out, "{pretty}");
                }
            }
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
            if idx > 0 && matches!(section, PresentationSection::Heading(_)) {
                let _ = writeln!(out);
            }
            self.render_section(section, &mut out);
        }

        Ok(out)
    }
}

fn clean_cell(text: &str) -> String {
    clean_terminal_text(text)
        .chars()
        .map(|character| {
            if character.is_control() || character == '\n' || character == '\t' {
                ' '
            } else {
                character
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn wrap_cell(text: &str, width: usize) -> Vec<String> {
    let characters = clean_cell(text).chars().collect::<Vec<_>>();
    if characters.is_empty() {
        return vec![String::new()];
    }
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut start = 0;
    while start < characters.len() {
        // La ligne s'arrête avant le premier caractère qui ferait dépasser `width` colonnes ;
        // elle porte au moins un caractère, même plus large que la colonne.
        let mut end = start;
        let mut used = 0;
        while end < characters.len() {
            let columns = char_width(characters[end]);
            if end > start && used + columns > width {
                break;
            }
            used += columns;
            end += 1;
        }
        if end < characters.len()
            && let Some(space) =
                characters[start..end].iter().rposition(|character| *character == ' ')
            && space > 0
        {
            end = start + space;
        }
        lines.push(characters[start..end].iter().collect::<String>().trim_end().to_owned());
        start = end;
        while start < characters.len() && characters[start] == ' ' {
            start += 1;
        }
    }
    lines
}

/// Plus petite largeur à laquelle une colonne est rétrécie avant de passer en fiches.
const MIN_COLUMN_WIDTH: usize = 8;

/// Largeur maximale d'une colonne d'identifiants courts qu'on refuse de couper.
const MAX_PROTECTED_WIDTH: usize = 24;

/// Rétrécit les colonnes les plus larges, chacune jusqu'à son plancher, jusqu'à ce que la
/// ligne tienne dans `budget` caractères (bordures et espaces compris). `None` quand même
/// les colonnes réduites ne tiennent pas.
fn fit_widths(mut widths: Vec<usize>, floors: &[usize], budget: usize) -> Option<Vec<usize>> {
    let overhead = 1 + 3 * widths.len();
    let available = budget.saturating_sub(overhead);
    while widths.iter().sum::<usize>() > available {
        let (index, _) = widths
            .iter()
            .copied()
            .enumerate()
            .filter(|(index, width)| {
                *width > floors.get(*index).copied().unwrap_or(MIN_COLUMN_WIDTH)
            })
            .max_by_key(|(index, width)| (*width, std::cmp::Reverse(*index)))?;
        widths[index] -= 1;
    }
    Some(widths)
}

fn table_border(widths: &[usize]) -> String {
    let mut border = String::from("+");
    for width in widths {
        border.push_str(&"-".repeat(width + 2));
        border.push('+');
    }
    border
}

fn clean_text(text: &str) -> String {
    clean_terminal_text(text)
}

/// Retire les séquences ANSI avant toute mise en page afin qu'un texte métier ne puisse
/// ni injecter des styles concurrents ni laisser des fragments tels que `[31m` visibles.
fn clean_terminal_text(text: &str) -> String {
    let mut characters = text.chars().peekable();
    let mut output = String::with_capacity(text.len());
    while let Some(character) = characters.next() {
        if character == '\u{1b}' {
            match characters.next() {
                Some('[') => {
                    for code in characters.by_ref() {
                        if ('@'..='~').contains(&code) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let mut escaped = false;
                    for code in characters.by_ref() {
                        if code == '\u{7}' || (escaped && code == '\\') {
                            break;
                        }
                        escaped = code == '\u{1b}';
                    }
                }
                Some(_) | None => {}
            }
            continue;
        }
        if (character.is_control() && character != '\n' && character != '\t')
            || nemo_domain::is_invisible_format(character)
        {
            continue;
        }
        output.push(character);
    }
    output
}

fn style_status_word(cell: &str, status: &str, color: bool) -> String {
    if !color {
        return cell.to_owned();
    }

    let tone = match status.trim().to_lowercase().as_str() {
        "ok" | "succès" | "completed" | "active" | "valide" | "approved" | "terminé"
        | "terminée" | "succeeded" => Some("32"),
        "warning" | "pending" | "attente" | "en cours" | "suspended" | "needs_review"
        | "in_progress" | "optional_missing" | "attention" | "avertissement" | "running"
        | "queued" => Some("33"),
        "error" | "failed" | "abandoned" | "abandonnée" | "échouée" | "échec" | "rejected"
        | "archivé" | "invalide" | "invalid" | "unsafe" | "cancelled" | "erreur" | "rejeté"
        | "incorrect" => Some("31"),
        _ => None,
    };
    tone.map_or_else(|| cell.to_owned(), |code| format!("\x1b[{code}m{cell}\x1b[0m"))
}
