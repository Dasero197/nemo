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
        // Terminé, « Quitter le guide » ou Échap : la lecture se ferme sans erreur.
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

/// Comment la lecture du guide s'est arrêtée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GuideExit {
    /// Lu jusqu'au bout.
    Finished,
    /// « Quitter le guide ».
    Left,
    /// Échap : la question est restée sans réponse.
    Escaped,
}

/// Affiche le guide page par page. Ctrl+C et les erreurs d'écran sortent en erreur ;
/// Échap est un résultat ([`GuideExit::Escaped`]) : `nemo guide` le traite comme
/// « Quitter », l'accueil le traite comme une pause.
pub(super) fn read_guide(pages: &[GuidePage]) -> Result<GuideExit> {
    read_pages(pages, &mut |page, choices| {
        emit_presentation(false, &page)?;
        prompt_function_key_choice("Guide", choices)
    })
}

/// [`read_guide`] sur un choix qu'on peut remplacer : `choose` affiche la page et
/// retourne l'index choisi.
fn read_pages(
    pages: &[GuidePage],
    choose: &mut dyn FnMut(PresentationModel, &[String]) -> Result<usize>,
) -> Result<GuideExit> {
    for (index, page) in pages.iter().enumerate() {
        crate::nemo_println!();
        let last = index + 1 == pages.len();
        let choices = if last {
            vec!["J'ai compris, terminer le guide".to_owned()]
        } else {
            vec!["J'ai compris, suivant".to_owned(), "Quitter le guide".to_owned()]
        };
        match choose(page_presentation(page, index + 1, pages.len()), &choices) {
            Ok(1) => return Ok(GuideExit::Left),
            Ok(_) => {}
            Err(error) if is_cancelled(&error) => return Ok(GuideExit::Escaped),
            Err(error) => return Err(error),
        }
    }
    Ok(GuideExit::Finished)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pages() -> Vec<GuidePage> {
        guide_pages()
    }

    #[test]
    fn reading_every_page_finishes_the_guide() -> Result<()> {
        let mut seen = 0;
        let exit = read_pages(&pages(), &mut |_, _| {
            seen += 1;
            Ok(0)
        })?;
        assert_eq!(exit, GuideExit::Finished);
        assert_eq!(seen, pages().len());
        Ok(())
    }

    #[test]
    fn quit_stops_the_guide_on_that_page() -> Result<()> {
        let mut seen = 0;
        let exit = read_pages(&pages(), &mut |_, _| {
            seen += 1;
            Ok(if seen == 2 { 1 } else { 0 })
        })?;
        assert_eq!(exit, GuideExit::Left);
        assert_eq!(seen, 2);
        Ok(())
    }

    #[test]
    fn escape_is_a_result_even_when_the_error_carries_context() -> Result<()> {
        let exit = read_pages(&pages(), &mut |_, _| Err(SelectionCancelled.into()))?;
        assert_eq!(exit, GuideExit::Escaped);
        let exit = read_pages(&pages(), &mut |_, _| {
            Err(anyhow::Error::from(SelectionCancelled).context("lecture"))
        })?;
        assert_eq!(exit, GuideExit::Escaped);
        Ok(())
    }

    #[test]
    fn ctrl_c_and_screen_errors_stay_errors() {
        let interrupted = read_pages(&pages(), &mut |_, _| Err(nemo_shutdown::Interrupted.into()));
        assert!(interrupted.is_err_and(|error| interruption_exit_code(&error).is_some()));
        let broken = read_pages(&pages(), &mut |_, _| Err(anyhow::anyhow!("écran perdu")));
        assert!(broken.is_err_and(|error| interruption_exit_code(&error).is_none()));
    }
}
