//! Pages du guide : courtes, une idée par page, avec les commandes exactes.

use serde::Serialize;

/// Bloc d'une page du guide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "content", rename_all = "snake_case")]
pub enum GuideBlock {
    Paragraph(&'static str),
    /// Mots et leur sens.
    Terms(Vec<(&'static str, &'static str)>),
    /// Commandes exactes et ce qu'elles font.
    Commands(Vec<(&'static str, &'static str)>),
    /// Conseil mis en avant.
    Tip(&'static str),
}

/// Une page du guide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GuidePage {
    /// Identifiant stable, pour afficher une page seule (`nemo guide vault`).
    pub id: &'static str,
    pub title: &'static str,
    pub blocks: Vec<GuideBlock>,
}

/// Pages du guide, dans l'ordre de lecture.
#[must_use]
pub fn guide_pages() -> Vec<GuidePage> {
    vec![
        GuidePage {
            id: "bienvenue",
            title: "Bienvenue dans Nemo",
            blocks: vec![
                GuideBlock::Paragraph(
                    "Nemo t'aide à suivre tes cours : il range tes supports et tes enregistrements, les transcrit, en tire des résumés, des notions et des questions, puis te fait réviser.",
                ),
                GuideBlock::Paragraph(
                    "Tes fichiers restent sur ton ordinateur, sauf quand tu lances une fonction qui en a besoin : l'IA envoie le texte de tes sources au fournisseur que tu choisis, la transcription à distance lui envoie l'audio, et la réception d'un fichier depuis un autre appareil (`nemo ingest add --upload --upload-tunnel`) fait passer le fichier par Cloudflare.",
                ),
                GuideBlock::Paragraph(
                    "Nemo se connecte aussi pour télécharger ses outils et ses modèles, et pour chercher une nouvelle version, sans rien envoyer de tes cours ; `nemo config defaults set update.check false` coupe cette vérification.",
                ),
                GuideBlock::Tip(
                    "Sans IA, tu peux déjà ranger, importer, transcrire en local, chercher et réviser avec tes propres questions.",
                ),
            ],
        },
        GuidePage {
            id: "vault",
            title: "Le vault : ton dossier Nemo",
            blocks: vec![
                GuideBlock::Paragraph(
                    "Le vault est le dossier où Nemo garde tout : sa base de données, les fichiers importés et les résultats. Un seul vault suffit pour toutes tes années.",
                ),
                GuideBlock::Paragraph(
                    "Choisis un disque avec de la place : l'audio pèse vite. Ne modifie pas le vault à la main, passe toujours par Nemo.",
                ),
                GuideBlock::Commands(vec![
                    ("nemo backup --verify", "sauvegarde le vault et vérifie la copie"),
                    ("nemo doctor", "vérifie le vault et ce qui manque sur l'ordinateur"),
                ]),
            ],
        },
        GuidePage {
            id: "organisation",
            title: "Comment Nemo range tes cours",
            blocks: vec![
                GuideBlock::Terms(vec![
                    ("Année", "une année académique, par exemple 2025-2026"),
                    ("Cours", "une matière de l'année"),
                    ("Séance", "un cours à une date donnée : les sources du jour y vont"),
                    ("Source", "un PDF, un texte ou un audio importé"),
                    (
                        "Contexte courant",
                        "l'année, le cours et la séance sur lesquels les commandes travaillent sans que tu les nommes",
                    ),
                ]),
                GuideBlock::Commands(vec![
                    ("nemo year new \"2025-2026\"", "crée une année"),
                    ("nemo course new \"Algorithmes\"", "crée un cours dans l'année courante"),
                    ("nemo session new --title \"Séance 1\"", "crée la séance du jour"),
                    ("nemo context show", "montre où tu en es"),
                ]),
            ],
        },
        GuidePage {
            id: "fonctions",
            title: "Ce que fait chaque fonction",
            blocks: vec![
                GuideBlock::Terms(vec![
                    ("Importer", "ajoute un PDF, un texte ou un audio à la séance courante"),
                    (
                        "Transcrire",
                        "change un audio en texte, en local ou par un service distant qui reçoit alors l'audio",
                    ),
                    ("Digest (IA)", "résumé structuré d'une séance, tiré de ses sources"),
                    ("Revue", "tu approuves, corriges ou rejettes chaque élément du digest"),
                    (
                        "Notions et questions",
                        "les thèmes de tes cours et ta banque de questions, écrits par toi ou proposés par l'IA",
                    ),
                    ("Quiz", "révision dans le terminal ou dans le navigateur"),
                    ("PDF", "support de cours ou d'examen mis en page"),
                    ("Recherche", "retrouve un cours, une séance ou un passage"),
                ]),
                GuideBlock::Tip(
                    "Les fonctions marquées IA et la transcription à distance demandent un fournisseur configuré ; les autres fonctionnent sans.",
                ),
            ],
        },
        GuidePage {
            id: "quotidien",
            title: "Les commandes du quotidien",
            blocks: vec![
                GuideBlock::Commands(vec![
                    ("nemo today", "la journée, ses séances et les traitements en cours"),
                    (
                        "nemo doc add cours.pdf --source professor_material",
                        "importe un support dans la séance courante",
                    ),
                    (
                        "nemo doc add seance.m4a --source professor_lecture",
                        "importe un enregistrement",
                    ),
                    ("nemo transcribe <ref>", "transcrit un audio importé"),
                    ("nemo digest run", "génère le digest de la séance courante (IA)"),
                    ("nemo review <run> adopt", "garde les éléments approuvés du digest"),
                    ("nemo quiz", "révise le cours courant"),
                    ("nemo search \"texte\"", "cherche partout dans le vault"),
                ]),
                GuideBlock::Paragraph(
                    "<ref> désigne un objet : son nom, son titre ou l'identifiant court qu'affichent les commandes.",
                ),
            ],
        },
        GuidePage {
            id: "aide",
            title: "Dans le doute",
            blocks: vec![
                GuideBlock::Commands(vec![
                    ("nemo guide", "relit ce guide"),
                    ("nemo <commande> --help", "l'aide d'une commande et de ses options"),
                    ("nemo discover", "toutes les commandes, avec leurs options"),
                    ("nemo doctor", "ce qui manque, et comment l'installer"),
                    ("nemo context show", "où tu en es"),
                ]),
                GuideBlock::Tip(
                    "Une commande qui modifie beaucoup de choses affiche d'abord un aperçu et demande ton accord.",
                ),
            ],
        },
    ]
}
