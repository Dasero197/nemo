//! Renderer JSON pour modèles de présentation structurés.

use super::{PresentationModel, PresentationRenderer};

/// Renderer JSON produisant le même modèle structuré que le renderer Pretty.
#[derive(Debug, Clone, Default)]
pub struct JsonRenderer {
    pub pretty: bool,
}

impl JsonRenderer {
    pub fn new(pretty: bool) -> Self {
        Self { pretty }
    }
}

impl PresentationRenderer for JsonRenderer {
    type Error = serde_json::Error;

    fn render(&self, model: &PresentationModel) -> Result<String, Self::Error> {
        if self.pretty {
            serde_json::to_string_pretty(model)
        } else {
            serde_json::to_string(model)
        }
    }
}
