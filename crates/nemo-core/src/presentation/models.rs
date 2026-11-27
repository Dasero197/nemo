//! Modèles de données de présentation structurés.

use serde::{Deserialize, Serialize};

use crate::InteractionRequest;

/// Tonalité sémantique pour les badges, alertes et statuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeTone {
    Default,
    Success,
    Warning,
    Error,
    Info,
    Muted,
}

/// Badge ou étiquette de statut structuré.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentationBadge {
    pub label: String,
    pub tone: BadgeTone,
}

impl PresentationBadge {
    pub fn new(label: impl Into<String>, tone: BadgeTone) -> Self {
        Self {
            label: label.into(),
            tone,
        }
    }

    pub fn success(label: impl Into<String>) -> Self {
        Self::new(label, BadgeTone::Success)
    }

    pub fn warning(label: impl Into<String>) -> Self {
        Self::new(label, BadgeTone::Warning)
    }

    pub fn error(label: impl Into<String>) -> Self {
        Self::new(label, BadgeTone::Error)
    }

    pub fn info(label: impl Into<String>) -> Self {
        Self::new(label, BadgeTone::Info)
    }

    pub fn muted(label: impl Into<String>) -> Self {
        Self::new(label, BadgeTone::Muted)
    }
}

/// Paire clé-valeur avec étiquette, valeur et éventuel badge de statut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValuePair {
    pub key: String,
    pub value: String,
    pub badge: Option<PresentationBadge>,
}

impl KeyValuePair {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            badge: None,
        }
    }

    pub fn with_badge(mut self, badge: PresentationBadge) -> Self {
        self.badge = Some(badge);
        self
    }
}

/// Groupe de paires clé-valeur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct KeyValueGroup {
    pub title: Option<String>,
    pub pairs: Vec<KeyValuePair>,
}

impl KeyValueGroup {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_title(title: impl Into<String>) -> Self {
        Self {
            title: Some(title.into()),
            pairs: Vec::new(),
        }
    }

    pub fn add(&mut self, key: impl Into<String>, value: impl Into<String>) -> &mut Self {
        self.pairs.push(KeyValuePair::new(key, value));
        self
    }

    pub fn add_pair(&mut self, pair: KeyValuePair) -> &mut Self {
        self.pairs.push(pair);
        self
    }
}

/// Tableau structuré avec en-têtes et lignes typées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PresentationTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub status_columns: Vec<usize>,
}

impl PresentationTable {
    pub fn new(headers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            headers: headers.into_iter().map(Into::into).collect(),
            rows: Vec::new(),
            status_columns: Vec::new(),
        }
    }

    pub fn with_status_columns(mut self, columns: impl IntoIterator<Item = usize>) -> Self {
        self.status_columns = columns.into_iter().collect();
        self
    }

    pub fn add_row(&mut self, row: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.rows.push(row.into_iter().map(Into::into).collect());
        self
    }
}

/// Liste ordonnée ou non-ordonnée d'éléments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentationList {
    pub ordered: bool,
    pub items: Vec<String>,
}

impl PresentationList {
    pub fn bullet(items: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            ordered: false,
            items: items.into_iter().map(Into::into).collect(),
        }
    }

    pub fn numbered(items: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            ordered: true,
            items: items.into_iter().map(Into::into).collect(),
        }
    }
}

/// Nœud d'un arbre hiérarchique de présentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeNode {
    pub label: String,
    pub badge: Option<PresentationBadge>,
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            badge: None,
            children: Vec::new(),
        }
    }

    pub fn with_badge(mut self, badge: PresentationBadge) -> Self {
        self.badge = Some(badge);
        self
    }

    pub fn add_child(&mut self, child: TreeNode) -> &mut Self {
        self.children.push(child);
        self
    }
}

/// Arbre structuré de présentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PresentationTree {
    pub root_nodes: Vec<TreeNode>,
}

impl PresentationTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_root(&mut self, node: TreeNode) -> &mut Self {
        self.root_nodes.push(node);
        self
    }
}

/// Panneau de contrôle ou conteneur d'affichage pour futures interfaces (GUI, TUI, Web).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentationPanel {
    pub title: String,
    pub badge: Option<PresentationBadge>,
    pub sections: Vec<PresentationSection>,
}

impl PresentationPanel {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            badge: None,
            sections: Vec::new(),
        }
    }

    pub fn with_badge(mut self, badge: PresentationBadge) -> Self {
        self.badge = Some(badge);
        self
    }

    pub fn add_section(&mut self, section: PresentationSection) -> &mut Self {
        self.sections.push(section);
        self
    }

    pub fn add_panel(&mut self, panel: PresentationPanel) -> &mut Self {
        self.sections.push(PresentationSection::Panel(panel));
        self
    }

    pub fn add_interaction(&mut self, request: InteractionRequest) -> &mut Self {
        self.sections.push(PresentationSection::Interaction(request));
        self
    }
}

/// Section contenue dans un modèle ou un panneau de présentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum PresentationSection {
    Heading(String),
    Paragraph(String),
    KeyValues(KeyValueGroup),
    Table(PresentationTable),
    List(PresentationList),
    Tree(PresentationTree),
    /// Panneau imbriqué, réutilisable dans les interfaces terminales et graphiques.
    Panel(PresentationPanel),
    /// Demande typée à présenter à l'utilisateur et à laquelle répondre via `OperationAction`.
    Interaction(InteractionRequest),
    RawJson(serde_json::Value),
}

/// Modèle de présentation racine et structuré, garantissant une séparation claire
/// entre la sémantique de présentation et les adaptateurs d'affichage (CLI Pretty, JSON, Web).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PresentationModel {
    pub title: Option<String>,
    pub badge: Option<PresentationBadge>,
    pub sections: Vec<PresentationSection>,
    /// Données métier structurées associées à cette présentation.
    /// Le renderer Pretty les ignore ; le renderer JSON les expose avec les mêmes sections.
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<serde_json::Value>,
}

impl PresentationModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Associe les données métier structurées à la présentation.
    pub fn with_data(mut self, value: serde_json::Value) -> Self {
        self.data = Some(value);
        self
    }

    /// Retourne les données métier associées, lorsqu'elles sont disponibles.
    #[must_use]
    pub fn data(&self) -> Option<&serde_json::Value> {
        self.data.as_ref()
    }

    pub fn with_title(title: impl Into<String>) -> Self {
        Self {
            title: Some(title.into()),
            badge: None,
            sections: Vec::new(),
            data: None,
        }
    }

    pub fn with_badge(mut self, badge: PresentationBadge) -> Self {
        self.badge = Some(badge);
        self
    }

    pub fn add_heading(&mut self, text: impl Into<String>) -> &mut Self {
        self.sections.push(PresentationSection::Heading(text.into()));
        self
    }

    pub fn add_paragraph(&mut self, text: impl Into<String>) -> &mut Self {
        self.sections.push(PresentationSection::Paragraph(text.into()));
        self
    }

    pub fn add_key_values(&mut self, group: KeyValueGroup) -> &mut Self {
        self.sections.push(PresentationSection::KeyValues(group));
        self
    }

    pub fn add_table(&mut self, table: PresentationTable) -> &mut Self {
        self.sections.push(PresentationSection::Table(table));
        self
    }

    pub fn add_list(&mut self, list: PresentationList) -> &mut Self {
        self.sections.push(PresentationSection::List(list));
        self
    }

    pub fn add_tree(&mut self, tree: PresentationTree) -> &mut Self {
        self.sections.push(PresentationSection::Tree(tree));
        self
    }

    /// Ajoute un panneau de contrôle ou de synthèse au modèle racine.
    pub fn add_panel(&mut self, panel: PresentationPanel) -> &mut Self {
        self.sections.push(PresentationSection::Panel(panel));
        self
    }

    /// Ajoute une interaction typée que l'adaptateur hôte peut présenter et résoudre.
    pub fn add_interaction(&mut self, request: InteractionRequest) -> &mut Self {
        self.sections.push(PresentationSection::Interaction(request));
        self
    }

    pub fn add_raw_json(&mut self, json: serde_json::Value) -> &mut Self {
        self.sections.push(PresentationSection::RawJson(json));
        self
    }
}
