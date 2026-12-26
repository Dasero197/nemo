//! Formulations qui nomment les types de fournisseur capables de transcrire de
//! l'audio. Elles viennent de `ProviderKind::audio_transcription_kinds`, pour
//! qu'ajouter un type n'oblige pas à rechercher les messages qui citent Gemini.
use super::*;

/// Les types qui transcrivent, prêts à entrer dans une phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranscriptionKinds {
    kinds: Vec<ProviderKind>,
}

impl TranscriptionKinds {
    /// Les types que Nemo sait faire transcrire.
    pub(crate) fn current() -> Self {
        Self { kinds: ProviderKind::audio_transcription_kinds() }
    }

    /// « A », « A et B » ou « A, B et C ».
    pub(crate) fn list(&self) -> String {
        let labels: Vec<&str> = self.kinds.iter().map(|kind| kind.label()).collect();
        match labels.as_slice() {
            [] => String::new(),
            [only] => (*only).to_owned(),
            [head @ .., last] => format!("{} et {last}", head.join(", ")),
        }
    }

    /// Refus d'un profil dont le type ne transcrit pas.
    pub(crate) fn refusal(&self, profile: &str, kind: ProviderKind) -> String {
        let (only, verb) =
            if self.kinds.len() > 1 { ("seuls", "permettent") } else { ("seul", "permet") };
        format!(
            "le profil `{profile}` ({}) ne transcrit pas d'audio ; {only} {} le {verb}",
            kind.as_str(),
            self.list()
        )
    }

    /// Commande qui déclare un profil de transcription : le type est nommé s'il
    /// n'y en a qu'un.
    pub(crate) fn declare_command(&self) -> hints::NemoCommand {
        match self.kinds.as_slice() {
            [only] => hints::provider_add_transcription(Some(only.as_str())),
            _ => hints::provider_add_transcription(None),
        }
    }

    /// « déclare un profil … avec `commande` », avec les types possibles.
    pub(crate) fn declare_sentence(&self) -> String {
        if self.kinds.len() > 1 {
            format!(
                "déclare un profil de l'un de ces types ({}) avec `{}`",
                self.list(),
                self.declare_command()
            )
        } else {
            format!("déclare un profil {} avec `{}`", self.list(), self.declare_command())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(kinds: &[ProviderKind]) -> TranscriptionKinds {
        TranscriptionKinds { kinds: kinds.to_vec() }
    }

    #[test]
    fn list_joins_in_french() {
        assert_eq!(with(&[ProviderKind::Gemini]).list(), "Google (Gemini)");
        assert_eq!(
            with(&[ProviderKind::Gemini, ProviderKind::OpenAi]).list(),
            "Google (Gemini) et OpenAI"
        );
        assert_eq!(
            with(&[ProviderKind::Gemini, ProviderKind::OpenAi, ProviderKind::Ollama]).list(),
            "Google (Gemini), OpenAI et Ollama"
        );
    }

    #[test]
    fn refusal_agrees_with_the_number_of_kinds() {
        let one = with(&[ProviderKind::Gemini]).refusal("m", ProviderKind::Ollama);
        assert_eq!(
            one,
            "le profil `m` (ollama) ne transcrit pas d'audio ; seul Google (Gemini) le permet"
        );
        let two =
            with(&[ProviderKind::Gemini, ProviderKind::OpenAi]).refusal("m", ProviderKind::Ollama);
        assert!(two.ends_with("seuls Google (Gemini) et OpenAI le permettent"), "{two}");
    }

    #[test]
    fn declare_sentence_names_the_kind_only_when_unique() {
        let one = with(&[ProviderKind::Gemini]).declare_sentence();
        assert!(
            one.contains("--kind gemini") && one.contains("--capability transcription"),
            "{one}"
        );
        let two = with(&[ProviderKind::Gemini, ProviderKind::OpenAi]).declare_sentence();
        assert!(
            two.contains("--kind <type>") && two.contains("(Google (Gemini) et OpenAI)"),
            "{two}"
        );
    }

    #[test]
    fn current_matches_the_capability_predicate() {
        let current = TranscriptionKinds::current();
        for kind in ProviderKind::ALL {
            assert_eq!(
                current.kinds.contains(&kind),
                kind.supports_audio_transcription(),
                "{kind:?}"
            );
        }
        assert!(current.list().contains("Google (Gemini)"));
    }
}
