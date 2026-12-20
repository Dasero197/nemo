//! `nemo guide` : les pages courtes du guide, une à une dans un terminal.
use super::*;

use nemo_core::presentation::{PresentationPanel, PresentationSection};
use nemo_onboarding::{GuideBlock, GuidePage, guide_pages};

pub(crate) fn run_guide(args: GuideArgs, json: bool, no_interactive: bool) -> Result<()> {
    let pages = guide_pages();
    let selected: Vec<&GuidePage> = match args.page.as_deref() {
        Some(id) => {
            let id = id.trim().to_lowercase();
            let page = pages.iter().find(|page| page.id == id).with_context(|| {
                format!(
                    "page de guide inconnue : `{id}` (pages : {})",
                    pages.iter().map(|page| page.id).collect::<Vec<_>>().join(", ")
                )
            })?;
            vec![page]
        }
        None => pages.iter().collect(),
    };
    if json {
        return emit(true, &serde_json::json!({ "pages": selected }));
    }
    if args.page.is_none() && can_ask(json, no_interactive) {
        read_guide(&pages)?;
        return Ok(());
    }
    for (index, page) in selected.into_iter().enumerate() {
        if index > 0 {
            crate::nemo_println!();
        }
        let number = pages.iter().position(|candidate| candidate.id == page.id).unwrap_or(0) + 1;
        emit_presentation(false, &page_presentation(page, number, pages.len()))?;
    }
    Ok(())
}

/// Affiche le guide page par page ; retourne `true` s'il a été lu jusqu'au bout.
pub(super) fn read_guide(pages: &[GuidePage]) -> Result<bool> {
    for (index, page) in pages.iter().enumerate() {
        crate::nemo_println!();
        emit_presentation(false, &page_presentation(page, index + 1, pages.len()))?;
        let last = index + 1 == pages.len();
        let choices = if last {
            vec!["J'ai compris, terminer le guide".to_owned()]
        } else {
            vec!["J'ai compris, suivant".to_owned(), "Quitter le guide".to_owned()]
        };
        if prompt_function_key_choice("Guide", &choices)? == 1 {
            return Ok(false);
        }
    }
    Ok(true)
}

fn page_presentation(page: &GuidePage, number: usize, total: usize) -> PresentationModel {
    let mut model = PresentationModel::with_title(page.title)
        .with_badge(PresentationBadge::info(format!("Guide {number}/{total}")));
    for block in &page.blocks {
        match block {
            GuideBlock::Paragraph(text) => {
                model.add_paragraph(*text);
            }
            GuideBlock::Terms(terms) => {
                let mut table = PresentationTable::new(["Mot", "Sens"]);
                for (term, meaning) in terms {
                    table.add_row([*term, *meaning]);
                }
                model.add_table(table);
            }
            // Une commande reste sur une ligne, pour être copiée telle quelle :
            // un tableau la couperait au-delà de sa largeur de cellule.
            GuideBlock::Commands(commands) => {
                let mut group = KeyValueGroup::new();
                for (command, effect) in commands {
                    group.add(*command, *effect);
                }
                model.add_key_values(group);
            }
            GuideBlock::Tip(text) => {
                let mut panel = PresentationPanel::new("À retenir");
                panel.add_section(PresentationSection::Paragraph((*text).to_owned()));
                model.add_panel(panel);
            }
        }
    }
    model
}
