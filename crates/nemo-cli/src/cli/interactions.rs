use super::*;
use std::io::Read;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalKey {
    Function(u8),
    Enter,
    Escape,
    Interrupt,
    Up,
    Down,
    Other(u8),
    Timeout,
}

/// Lecteur temporaire de touches fonctionnelles.
///
/// Sous Unix, le terminal passe en mode non canonique avec écho désactivé et un délai de lecture
/// court. Le mode exact précédent est restauré automatiquement à la destruction du lecteur.
pub(crate) struct FunctionKeyReader {
    #[cfg(unix)]
    _terminal_mode: UnixTerminalMode,
    /// Le moniteur de focus est suspendu tant que le clavier est lu ici ; il est
    /// relâché après la restauration du mode du terminal (ordre des champs).
    _focus_pause: nemo_notify::focus::Pause,
}

#[cfg(unix)]
struct UnixTerminalMode {
    previous_state: String,
}

/// Mode du terminal à rendre si un signal termine Nemo pendant la lecture des
/// touches : `process::exit` ne détruit pas le lecteur, son `Drop` ne passerait
/// pas et le terminal resterait sans écho.
#[cfg(unix)]
static ACTIVE_TERMINAL_STATE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(unix)]
fn remember_terminal_state(state: Option<String>) -> Option<String> {
    static RESTORE_ON_EXIT: std::sync::Once = std::sync::Once::new();
    RESTORE_ON_EXIT.call_once(|| {
        nemo_shutdown::on_exit(|| {
            if let Some(state) = remember_terminal_state(None) {
                restore_terminal_state(&state);
            }
        });
    });
    let mut active =
        ACTIVE_TERMINAL_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    std::mem::replace(&mut *active, state)
}

#[cfg(unix)]
impl UnixTerminalMode {
    fn try_enter() -> Result<Option<Self>> {
        let state = match ProcessCommand::new("stty").arg("-g").stdin(Stdio::inherit()).output() {
            Ok(output) if output.status.success() => output,
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("lecture de l'état du terminal impossible"),
        };
        let previous_state = String::from_utf8_lossy(&state.stdout).trim().to_owned();
        if previous_state.is_empty() {
            return Ok(None);
        }

        let status = ProcessCommand::new("stty")
            .args(["-icanon", "-echo", "-isig", "min", "0", "time", "1"])
            .stdin(Stdio::inherit())
            .status()
            .context("configuration du terminal pour les touches fonctionnelles impossible")?;
        if !status.success() {
            restore_terminal_state(&previous_state);
            bail!("impossible d'activer la lecture immédiate des touches du terminal");
        }
        remember_terminal_state(Some(previous_state.clone()));
        Ok(Some(Self { previous_state }))
    }
}

#[cfg(unix)]
fn restore_terminal_state(previous_state: &str) {
    let _restore = ProcessCommand::new("stty")
        .arg(previous_state)
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(unix)]
impl Drop for UnixTerminalMode {
    fn drop(&mut self) {
        // La restauration est best-effort dans Drop ; toutes les sorties normales et les erreurs
        // passent ici, sans remplacer l'erreur primaire par une erreur de nettoyage.
        remember_terminal_state(None);
        restore_terminal_state(&self.previous_state);
    }
}

/// Lecture d'une saisie masquée (clé API, phrase secrète).
///
/// `rpassword` coupe l'écho et ne le rend que dans son `Drop` : si un signal termine Nemo pendant
/// la saisie, `process::exit` ne l'exécute pas. L'état du terminal est donc confié au hook de
/// sortie le temps de la lecture.
pub(crate) fn prompt_masked(prompt: &str) -> Result<String> {
    let _restore = MaskedInputGuard::enter();
    rpassword::prompt_password(prompt).map_err(masked_read_error)
}

/// Traduit l'échec d'une saisie masquée : la fin de saisie (Ctrl+D) dit la même chose que
/// pour une question ordinaire, et le texte anglais du système n'est pas montré.
fn masked_read_error(error: io::Error) -> anyhow::Error {
    match error.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::Interrupted => InputEnded.into(),
        kind => {
            tracing::debug!(%error, ?kind, "lecture masquée impossible");
            anyhow::anyhow!(
                "le terminal ne permet pas la saisie masquée ; lance la commande dans un terminal interactif"
            )
        }
    }
}

/// Garde l'état du terminal le temps d'une saisie masquée.
struct MaskedInputGuard {
    #[cfg(unix)]
    state: Option<String>,
}

impl MaskedInputGuard {
    fn enter() -> Self {
        #[cfg(unix)]
        {
            let state = ProcessCommand::new("stty")
                .arg("-g")
                .stdin(Stdio::inherit())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
                .filter(|state| !state.is_empty());
            Self::with_state(state)
        }
        #[cfg(not(unix))]
        {
            Self {}
        }
    }

    #[cfg(unix)]
    fn with_state(state: Option<String>) -> Self {
        if state.is_some() {
            remember_terminal_state(state.clone());
        }
        Self { state }
    }
}

impl Drop for MaskedInputGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(state) = &self.state {
            remember_terminal_state(None);
            restore_terminal_state(state);
        }
    }
}

impl FunctionKeyReader {
    /// Retourne `None` lorsque l'entrée/sortie n'est pas un terminal, que `TERM` est absent ou
    /// `dumb`, ou que `stty` est absent.
    /// L'appelant peut alors conserver le parcours textuel compatible avec les pipes et Windows.
    pub(crate) fn try_new() -> Result<Option<Self>> {
        Self::try_new_with(super::terminal::detect().raw_keys)
    }

    /// Variante testable : `raw_keys` vient de la décision sur les capacités du terminal.
    fn try_new_with(raw_keys: bool) -> Result<Option<Self>> {
        if !raw_keys {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            let focus_pause = nemo_notify::focus::pause();
            let Some(terminal_mode) = UnixTerminalMode::try_enter()? else {
                return Ok(None);
            };
            Ok(Some(Self { _terminal_mode: terminal_mode, _focus_pause: focus_pause }))
        }
        #[cfg(not(unix))]
        {
            Ok(None)
        }
    }

    /// Lit une seule touche. `Timeout` est émis périodiquement pour permettre aux opérations
    /// longues d'actualiser leur compteur sans attendre une nouvelle entrée utilisateur.
    pub(crate) fn read_key(&mut self) -> Result<TerminalKey> {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        read_terminal_key(&mut input).context("lecture d'une touche du terminal impossible")
    }
}

pub(crate) fn prompt_line(prompt: &str) -> Result<String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_line_from(&mut input, &mut output, prompt)
}

/// Lit l'entrée standard ligne par ligne sur un fil dédié : l'appelant attend
/// avec un délai et reste réactif (arrêt demandé, surveillance d'un périphérique).
/// Le fil se termine à la fin de l'entrée ou quand le récepteur est abandonné.
pub(crate) fn spawn_stdin_line_reader() -> Result<std::sync::mpsc::Receiver<String>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("nemo-stdin-lines".to_owned()).spawn(move || {
        let stdin = io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.lock().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if sender.send(line.trim().to_owned()).is_err() {
                        break;
                    }
                }
            }
        }
    })?;
    Ok(receiver)
}

/// Affiche une invite sur la sortie standard via le renderer partagé, sans lire.
pub(crate) fn render_prompt(prompt: &str) -> Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    super::output::render_paragraph_to(&mut output, prompt, false, false)?;
    output.flush()?;
    Ok(())
}

/// Émet toute invite via le renderer partagé, puis lit une ligne sur le flux d'entrée fourni.
///
/// Échap (touche seule, puis Entrée) n'est pas du texte : la question reste sans réponse
/// ([`SelectionCancelled`]), comme sur les choix à touches. Les séquences des flèches et des
/// touches de fonction, que le terminal écrit dans la ligne, sont ignorées.
pub(crate) fn prompt_line_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<String> {
    let _waiting = nemo_notify::awaiting_input(prompt);
    super::output::render_paragraph_to(output, prompt, false, false)?;
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        // Message neutre : l'invite sert aussi au quiz, à la relecture et à l'accueil,
        // qui ajoutent chacun la commande qui reprend, quand il y en a une.
        return Err(InputEnded.into());
    }
    let typed = without_key_sequences(&answer);
    if typed.contains('\u{1b}') {
        return Err(SelectionCancelled.into());
    }
    Ok(typed.trim().to_owned())
}

/// `text` sans les séquences que le terminal écrit pour les flèches et les touches de
/// fonction (`ESC [ … lettre`, `ESC O lettre`). Un Échap isolé reste.
fn without_key_sequences(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\u{1b}' {
            kept.push(character);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
            }
            Some('O') => {
                chars.next();
                chars.next();
            }
            _ => kept.push(character),
        }
    }
    kept
}

/// La saisie s'est terminée sans réponse (Ctrl+D, entrée fermée).
#[derive(Debug)]
pub(crate) struct InputEnded;

impl std::fmt::Display for InputEnded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("saisie interrompue : la question n'a pas reçu de réponse")
    }
}

impl std::error::Error for InputEnded {}

/// Un saut de ligne à écrire avant un avis quand Ctrl+D a fermé une question sur un terminal :
/// la ligne de la question est encore ouverte, l'avis irait se coller derrière elle.
pub(crate) fn line_break_after_prompt(error: &anyhow::Error) -> &'static str {
    use std::io::IsTerminal;
    if is_input_ended(error) && std::io::stdin().is_terminal() { "\n" } else { "" }
}

/// Vrai quand `error`, ou l'une de ses causes, est une fin de saisie ([`InputEnded`]).
pub(crate) fn is_input_ended(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<InputEnded>())
}

/// Pose `prompt` jusqu'à ce que `validate` accepte la réponse. Une réponse refusée est
/// expliquée et la question revient : elle n'abandonne pas le parcours en cours.
pub(crate) fn prompt_text<T>(
    prompt: &str,
    validate: impl FnMut(&str) -> std::result::Result<T, String>,
) -> Result<T> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_text_from(&mut input, &mut output, prompt, validate)
}

pub(crate) fn prompt_text_from<R: BufRead, W: Write, T>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
    mut validate: impl FnMut(&str) -> std::result::Result<T, String>,
) -> Result<T> {
    loop {
        let answer = prompt_line_from(input, output, prompt)?;
        match validate(&answer) {
            Ok(value) => return Ok(value),
            Err(reason) => super::output::render_paragraph_to(
                output,
                &format!("{reason} ; corrige, ou Échap pour arrêter."),
                true,
                false,
            )?,
        }
    }
}

/// Avis à donner si un signal termine Nemo pendant une question en mode ligne. En mode ligne,
/// Ctrl+C est un signal : le superviseur quitte avec le code 130 avant que la commande puisse
/// dire que son travail reste ouvert. L'avis passe donc par le hook de sortie.
static INTERRUPT_ADVICE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Garde de [`advise_on_interrupt`] : rend l'avis précédent à sa chute.
pub(crate) struct InterruptAdvice {
    previous: Option<String>,
}

/// Tant que la garde vit, un signal d'arrêt écrit `advice` avant la sortie du processus.
pub(crate) fn advise_on_interrupt(advice: impl Into<String>) -> InterruptAdvice {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        nemo_shutdown::on_exit(|| {
            let advice =
                INTERRUPT_ADVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            if let Some(advice) = advice {
                // Le terminal a écho « ^C » sans retour à la ligne.
                crate::nemo_eprintln!("\n{advice}");
            }
        });
    });
    let mut current = INTERRUPT_ADVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    InterruptAdvice { previous: current.replace(advice.into()) }
}

impl Drop for InterruptAdvice {
    fn drop(&mut self) {
        *INTERRUPT_ADVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            self.previous.take();
    }
}

/// Échap pendant un choix : la question est laissée sans réponse.
#[derive(Debug)]
pub(crate) struct SelectionCancelled;

impl std::fmt::Display for SelectionCancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("sélection annulée")
    }
}

impl std::error::Error for SelectionCancelled {}

/// Vrai quand `error`, ou l'une de ses causes, est un Échap ([`SelectionCancelled`]) :
/// une réponse laissée en suspens, pas un échec. Ctrl+C reste distinct
/// (`nemo_shutdown::Interrupted`).
pub(crate) fn is_cancelled(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<SelectionCancelled>())
}

/// Présente une sélection paginée et retourne immédiatement l'index de la touche F choisie.
/// Jusqu'à 12 options sont directement liées à F1–F12. Au-delà, F1–F10 sélectionnent et
/// F11/F12 naviguent entre les pages. Échap annule la sélection.
pub(crate) fn prompt_function_key_choice(prompt: &str, options: &[String]) -> Result<usize> {
    if options.is_empty() {
        bail!("aucune option disponible pour cette sélection");
    }
    let _waiting = nemo_notify::awaiting_input(prompt);
    if let Some(mut reader) = FunctionKeyReader::try_new()? {
        return prompt_function_key_choice_with_reader(prompt, options, &mut || reader.read_key());
    }
    prompt_function_key_choice_from_line(prompt, options)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FunctionKeyChoiceAction {
    Select(usize),
    PreviousPage,
    NextPage,
    Cancel,
    Interrupt,
    Wait,
}

fn function_key_choice_action(
    key: TerminalKey,
    start: usize,
    visible_options: usize,
    page: usize,
    page_count: usize,
) -> FunctionKeyChoiceAction {
    match key {
        TerminalKey::Function(number) if number > 0 && usize::from(number) <= visible_options => {
            FunctionKeyChoiceAction::Select(start + usize::from(number - 1))
        }
        TerminalKey::Function(11) if page_count > 1 && page > 0 => {
            FunctionKeyChoiceAction::PreviousPage
        }
        TerminalKey::Function(12) if page_count > 1 && page + 1 < page_count => {
            FunctionKeyChoiceAction::NextPage
        }
        TerminalKey::Escape => FunctionKeyChoiceAction::Cancel,
        TerminalKey::Interrupt => FunctionKeyChoiceAction::Interrupt,
        TerminalKey::Timeout
        | TerminalKey::Enter
        | TerminalKey::Up
        | TerminalKey::Down
        | TerminalKey::Other(_)
        | TerminalKey::Function(_) => FunctionKeyChoiceAction::Wait,
    }
}

fn prompt_function_key_choice_with_reader(
    prompt: &str,
    options: &[String],
    read_key: &mut dyn FnMut() -> Result<TerminalKey>,
) -> Result<usize> {
    let page_size = if options.len() <= 12 { 12 } else { 10 };
    let mut page = 0_usize;
    let page_count = options.len().div_ceil(page_size);

    loop {
        let start = page * page_size;
        let end = (start + page_size).min(options.len());
        let mut model = PresentationModel::with_title(prompt);
        let mut table = PresentationTable::new(["Touche", "Action"]);
        for (offset, label) in options[start..end].iter().enumerate() {
            table.add_row([format!("F{}", offset + 1), label.clone()]);
        }
        if page_count > 1 {
            table.add_row([
                "F11".to_owned(),
                if page > 0 { "Page précédente" } else { "Début de liste" }.to_owned(),
            ]);
            table.add_row([
                "F12".to_owned(),
                if page + 1 < page_count { "Page suivante" } else { "Fin de liste" }.to_owned(),
            ]);
        }
        model.add_table(table);
        let keys =
            if end - start == 1 { "F1".to_owned() } else { format!("F1–F{}", end - start) };
        model.add_paragraph(format!(
            "Appuie directement sur {keys} pour choisir{} ; Échap pour annuler.",
            if page_count > 1 { " · F11/F12 pour naviguer" } else { "" },
        ));
        emit_presentation(false, &model)?;

        // Un délai de lecture n'est pas un changement d'état de l'interface : on reste
        // dans cette boucle sans réémettre le panneau. Seule une navigation change de page.
        let next_page = loop {
            let action =
                function_key_choice_action(read_key()?, start, end - start, page, page_count);
            match action {
                FunctionKeyChoiceAction::Select(index) => return Ok(index),
                FunctionKeyChoiceAction::PreviousPage => break page - 1,
                FunctionKeyChoiceAction::NextPage => break page + 1,
                FunctionKeyChoiceAction::Cancel => return Err(SelectionCancelled.into()),
                // Ctrl+C arrive ici comme une touche (`-isig`) : il interrompt la
                // commande comme partout ailleurs, avec le code 130.
                FunctionKeyChoiceAction::Interrupt => return Err(nemo_shutdown::Interrupted.into()),
                FunctionKeyChoiceAction::Wait => {}
            }
        };
        page = next_page;
    }
}

fn prompt_function_key_choice_from_line(prompt: &str, options: &[String]) -> Result<usize> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_function_key_choice_from(&mut input, &mut output, prompt, options)
}

/// Index désigné par la réponse tapée d'un choix : `F3`, `3` ou le texte de l'option.
fn parse_line_choice(answer: &str, options: &[String]) -> Option<usize> {
    let normalized = answer.trim();
    let key_number = normalized
        .strip_prefix('f')
        .or_else(|| normalized.strip_prefix('F'))
        .and_then(|value| value.parse::<usize>().ok());
    key_number
        .filter(|number| (1..=12).contains(number))
        .map(|number| number - 1)
        .or_else(|| normalized.parse::<usize>().ok().and_then(|value| value.checked_sub(1)))
        .filter(|index| *index < options.len())
        .or_else(|| options.iter().position(|option| option.eq_ignore_ascii_case(normalized)))
}

/// Repli en lignes de [`prompt_function_key_choice`] sur un flux d'entrée et de
/// sortie fournis : la liste est rendue puis la réponse tapée est relue jusqu'à
/// ce qu'elle désigne une option. Les tests, sans terminal, passent par ici.
pub(crate) fn prompt_function_key_choice_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
    options: &[String],
) -> Result<usize> {
    if options.is_empty() {
        bail!("aucune option disponible pour cette sélection");
    }
    let mut model = PresentationModel::with_title(prompt);
    let mut table = PresentationTable::new(["Touche", "Action"]);
    for (index, label) in options.iter().enumerate() {
        table.add_row([format!("F{} / {}", (index % 12) + 1, index + 1), label.clone()]);
    }
    model.add_table(table);
    super::output::render_model_to(output, false, &model, false)?;
    loop {
        let answer = prompt_line_from(input, output, "Choix (F1–F12 ou numéro) > ")?;
        if let Some(index) = parse_line_choice(&answer, options) {
            return Ok(index);
        }
        let refusal = PresentationModel::with_title("Choix invalide")
            .with_badge(PresentationBadge::warning("Valeur refusée"));
        super::output::render_model_to(output, false, &refusal, false)?;
    }
}

/// Règle unique des confirmations : une commande ne pose une question que sans `--json`,
/// sans `--no-interactive`, et avec un terminal en entrée comme en sortie. Sinon elle
/// exige `--yes` ou n'exécute rien.
pub(crate) fn can_ask(json: bool, no_interactive: bool) -> bool {
    can_ask_given(json, no_interactive, super::output::is_interactive_terminal())
}

/// La règle de [`can_ask`], pour un état de terminal donné. La question s'écrit sur la sortie
/// standard : redirigée vers un fichier, elle y serait perdue et la commande attendrait une
/// réponse que personne ne voit.
fn can_ask_given(json: bool, no_interactive: bool, terminal_in_and_out: bool) -> bool {
    !json && !no_interactive && terminal_in_and_out
}

/// Question oui/non d'une confirmation « faire / ne pas faire » : Échap vaut « non ». La
/// commande affiche alors son propre message d'annulation (et, quand il y en a une, la commande
/// de reprise) au lieu de sortir en « sélection annulée ». Une question dont « non » laisse la
/// commande se poursuivre (échantillon de bruit, tests facultatifs, mises à jour) et celles d'un
/// parcours qui se met en pause sur Échap (`nemo setup`, accueil) passent par
/// [`prompt_yes_no_or_cancel`] : Échap y annule la commande.
pub(crate) fn prompt_yes_no(prompt: &str) -> Result<bool> {
    escape_is_no(prompt_yes_no_or_cancel(prompt))
}

/// Échap sur une confirmation est un « non » ; toute autre erreur (Ctrl+C, fin de l'entrée)
/// reste une erreur.
fn escape_is_no(answer: Result<bool>) -> Result<bool> {
    match answer {
        Err(error) if is_cancelled(&error) => Ok(false),
        other => other,
    }
}

/// Question oui/non dont Échap reste sans réponse ([`SelectionCancelled`]) : le parcours
/// guidé qui la pose se met en pause au lieu de prendre « non » pour une réponse.
pub(crate) fn prompt_yes_no_or_cancel(prompt: &str) -> Result<bool> {
    let _waiting = nemo_notify::awaiting_input(prompt);
    if let Some(mut reader) = FunctionKeyReader::try_new()? {
        let choices = ["Oui".to_owned(), "Non".to_owned()];
        return prompt_function_key_choice_with_reader(prompt, &choices, &mut || reader.read_key())
            .map(|index| index == 0);
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_yes_no_from(&mut input, &mut output, prompt)
}

/// Pose une question oui/non directement sur le terminal (`/dev/tty`, `CONIN$`), sans
/// passer par l'entrée standard que la commande en cours peut tenir. La question
/// s'affiche sur la sortie d'erreur.
pub(crate) fn prompt_yes_no_on_terminal(prompt: &str) -> Result<bool> {
    #[cfg(unix)]
    const TERMINAL: &str = "/dev/tty";
    #[cfg(not(unix))]
    const TERMINAL: &str = "CONIN$";
    prompt_yes_no_on_reader(&mut io::BufReader::new(std::fs::File::open(TERMINAL)?), prompt)
}

fn prompt_yes_no_on_reader<R: BufRead>(input: &mut R, prompt: &str) -> Result<bool> {
    // Pas de `lock()` : le verrou de la sortie d'erreur ne doit pas rester pris pendant
    // l'attente de la réponse, sinon le fil des signaux ne peut plus écrire l'avis
    // d'arrêt forcé (second Ctrl+C) et le processus ne se termine jamais.
    let mut output = io::stderr();
    prompt_yes_no_from(input, &mut output, prompt)
}

pub(crate) fn prompt_yes_no_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<bool> {
    loop {
        let answer =
            prompt_line_from(input, output, &format!("{prompt} [o/N] "))?.to_ascii_lowercase();
        match answer.as_str() {
            "o" | "oui" | "y" | "yes" => return Ok(true),
            "" | "n" | "non" | "no" => return Ok(false),
            _ => {
                super::output::render_paragraph_to(output, "Réponds par oui ou non.", true, false)?
            }
        }
    }
}

fn read_terminal_key<R: Read>(input: &mut R) -> io::Result<TerminalKey> {
    let Some(first) = read_byte(input)? else {
        return Ok(TerminalKey::Timeout);
    };
    match first {
        b'\r' | b'\n' => Ok(TerminalKey::Enter),
        0x1b => read_escape_key(input),
        0x03 => Ok(TerminalKey::Interrupt),
        byte => Ok(TerminalKey::Other(byte)),
    }
}

fn read_escape_key<R: Read>(input: &mut R) -> io::Result<TerminalKey> {
    let Some(prefix) = read_byte(input)? else {
        return Ok(TerminalKey::Escape);
    };
    match prefix {
        b'O' => {
            let Some(code) = read_byte(input)? else {
                return Ok(TerminalKey::Escape);
            };
            Ok(match code {
                b'P' => TerminalKey::Function(1),
                b'Q' => TerminalKey::Function(2),
                b'R' => TerminalKey::Function(3),
                b'S' => TerminalKey::Function(4),
                _ => TerminalKey::Other(code),
            })
        }
        b'[' => {
            let Some(first) = read_byte(input)? else {
                return Ok(TerminalKey::Escape);
            };
            if first == b'[' {
                let Some(code) = read_byte(input)? else {
                    return Ok(TerminalKey::Escape);
                };
                return Ok(match code {
                    b'A' => TerminalKey::Function(1),
                    b'B' => TerminalKey::Function(2),
                    b'C' => TerminalKey::Function(3),
                    b'D' => TerminalKey::Function(4),
                    b'E' => TerminalKey::Function(5),
                    _ => TerminalKey::Other(code),
                });
            }
            let mut sequence = vec![first];
            while sequence.len() < 12 {
                if sequence.last().is_some_and(|byte| (0x40..=0x7e).contains(byte)) {
                    break;
                }
                let Some(byte) = read_byte(input)? else {
                    break;
                };
                sequence.push(byte);
            }
            Ok(decode_csi_sequence(&sequence))
        }
        _ => Ok(TerminalKey::Escape),
    }
}

fn read_byte<R: Read>(input: &mut R) -> io::Result<Option<u8>> {
    let mut byte = [0_u8; 1];
    match input.read(&mut byte)? {
        0 => Ok(None),
        _ => Ok(Some(byte[0])),
    }
}

fn decode_csi_sequence(sequence: &[u8]) -> TerminalKey {
    if sequence.is_empty() {
        return TerminalKey::Escape;
    }
    let Some(&final_byte) = sequence.last() else {
        return TerminalKey::Escape;
    };
    match final_byte {
        b'A' => return TerminalKey::Up,
        b'B' => return TerminalKey::Down,
        _ => {}
    }
    if final_byte != b'~' {
        return TerminalKey::Other(final_byte);
    }
    // Le dernier octet est le terminateur CSI (`~`), il ne fait pas partie
    // du premier paramètre numérique (11, 12, ..., 24).
    let parameters = &sequence[..sequence.len() - 1];
    let number = parameters
        .split(|byte| *byte == b';')
        .next()
        .and_then(|digits| std::str::from_utf8(digits).ok())
        .and_then(|digits| digits.parse::<u8>().ok());
    match number {
        Some(11) => TerminalKey::Function(1),
        Some(12) => TerminalKey::Function(2),
        Some(13) => TerminalKey::Function(3),
        Some(14) => TerminalKey::Function(4),
        Some(15) => TerminalKey::Function(5),
        Some(17) => TerminalKey::Function(6),
        Some(18) => TerminalKey::Function(7),
        Some(19) => TerminalKey::Function(8),
        Some(20) => TerminalKey::Function(9),
        Some(21) => TerminalKey::Function(10),
        Some(23) => TerminalKey::Function(11),
        Some(24) => TerminalKey::Function(12),
        _ => TerminalKey::Other(final_byte),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn escape_on_a_confirmation_is_a_no_but_other_errors_stay_errors() -> Result<()> {
        use super::escape_is_no;
        assert!(!escape_is_no(Err(SelectionCancelled.into()))?);
        assert!(!escape_is_no(Err(anyhow::Error::from(SelectionCancelled).context("x")))?);
        assert!(escape_is_no(Ok(true))?);
        let interrupted = escape_is_no(Err(nemo_shutdown::Interrupted.into()));
        assert!(interrupted.is_err_and(|error| error.is::<nemo_shutdown::Interrupted>()));
        Ok(())
    }

    #[test]
    fn escape_typed_on_a_line_prompt_leaves_the_question_unanswered() {
        let mut output = Vec::new();
        let answer = super::prompt_line_from(&mut Cursor::new("a,\u{1b}\n"), &mut output, "> ");
        assert!(answer.is_err_and(|error| super::is_cancelled(&error)));
    }

    #[test]
    fn arrow_and_function_key_sequences_typed_on_a_line_are_not_text() -> Result<()> {
        let mut output = Vec::new();
        let answer = super::prompt_line_from(
            &mut Cursor::new("a\u{1b}[A,b\u{1b}OP\u{1b}[15~\n"),
            &mut output,
            "> ",
        )?;
        assert_eq!(answer, "a,b");
        Ok(())
    }

    #[test]
    fn the_end_of_input_on_a_line_prompt_is_a_typed_error() {
        let mut output = Vec::new();
        let answer = super::prompt_line_from(&mut Cursor::new(""), &mut output, "> ");
        assert!(answer.is_err_and(|error| super::is_input_ended(&error)));
    }

    #[test]
    fn a_refused_text_answer_is_explained_and_asked_again() -> Result<()> {
        let mut output = Vec::new();
        let value =
            super::prompt_text_from(&mut Cursor::new("\nz\nok\n"), &mut output, "> ", |typed| {
                if typed == "ok" { Ok(typed.to_owned()) } else { Err(format!("`{typed}` refusé")) }
            })?;
        assert_eq!(value, "ok");
        let shown = String::from_utf8(output)?;
        assert!(shown.contains("`` refusé ; corrige, ou Échap pour arrêter."), "{shown}");
        assert!(shown.contains("`z` refusé"), "{shown}");
        Ok(())
    }

    #[test]
    fn a_refused_text_answer_never_ends_the_command_but_escape_does() {
        let mut output = Vec::new();
        let result: Result<String> =
            super::prompt_text_from(&mut Cursor::new("z\n\u{1b}\n"), &mut output, "> ", |_| {
                Err("non".to_owned())
            });
        assert!(result.is_err_and(|error| super::is_cancelled(&error)));
    }

    fn current_advice() -> Option<String> {
        super::INTERRUPT_ADVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    #[test]
    fn the_interrupt_advice_is_restored_when_a_nested_scope_ends() {
        let outer = super::advise_on_interrupt("externe");
        {
            let _inner = super::advise_on_interrupt("interne");
            let current = current_advice();
            assert_eq!(current.as_deref(), Some("interne"));
        }
        let current = current_advice();
        assert_eq!(current.as_deref(), Some("externe"));
        drop(outer);
        assert!(current_advice().is_none());
    }

    use super::{
        FunctionKeyChoiceAction, SelectionCancelled, TerminalKey, decode_csi_sequence,
        function_key_choice_action, prompt_function_key_choice_with_reader, read_terminal_key,
    };
    use anyhow::{Context, Result};
    use std::io::Cursor;

    /// Lecteur qui reste bloqué tant qu'on ne lui envoie pas la réponse.
    struct BlockedReader {
        waiting: std::sync::mpsc::Sender<()>,
        answer: std::sync::mpsc::Receiver<&'static [u8]>,
    }

    impl std::io::Read for BlockedReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.waiting.send(());
            let bytes = self.answer.recv().unwrap_or(b"");
            buffer[..bytes.len()].copy_from_slice(bytes);
            Ok(bytes.len())
        }
    }

    #[test]
    fn the_quit_question_does_not_hold_the_error_stream_while_it_waits() -> Result<()> {
        let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
        let (answer_tx, answer_rx) = std::sync::mpsc::channel();
        let asker = std::thread::spawn(move || {
            let mut input =
                std::io::BufReader::new(BlockedReader { waiting: waiting_tx, answer: answer_rx });
            super::prompt_yes_no_on_reader(&mut input, "Quitter ?")
        });
        waiting_rx.recv().context("la question attend sa réponse")?;
        // Le fil des signaux écrit l'avis d'arrêt forcé pendant l'attente.
        let (written_tx, written_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(std::io::stderr().lock());
            let _ = written_tx.send(());
        });
        let free = written_rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        answer_tx.send(b"o\n").context("réponse envoyée")?;
        let answered = asker.join().map_err(|_| anyhow::anyhow!("fil de la question"))??;
        assert!(answered);
        assert!(free, "la sortie d'erreur est restée verrouillée pendant la question");
        Ok(())
    }

    #[test]
    fn no_line_break_is_added_for_errors_that_are_not_an_ended_input() {
        let other = anyhow::anyhow!("autre erreur");
        assert_eq!(super::line_break_after_prompt(&other), "");
        // Sans terminal (tests, tube), aucune ligne de question n'est restée ouverte.
        let ended: anyhow::Error = super::InputEnded.into();
        assert_eq!(super::line_break_after_prompt(&ended), "");
    }

    #[test]
    fn a_masked_prompt_ended_with_ctrl_d_reads_like_any_other_prompt() {
        let end = std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "unexpected end of file");
        let message = format!("{:#}", super::masked_read_error(end));
        assert_eq!(message, "saisie interrompue : la question n'a pas reçu de réponse");
        let other = std::io::Error::from_raw_os_error(5);
        let message = format!("{:#}", super::masked_read_error(other));
        assert!(message.contains("saisie masquée") && !message.contains("os error"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn masked_input_hands_the_terminal_state_to_the_exit_hook_until_it_ends() {
        let guard = super::MaskedInputGuard::with_state(Some(String::from("sane")));
        let held = super::remember_terminal_state(Some(String::from("sane")));
        assert_eq!(held.as_deref(), Some("sane"));
        drop(guard);
        assert_eq!(super::remember_terminal_state(None), None);
    }

    #[test]
    fn end_of_input_error_names_no_command() -> Result<()> {
        let result =
            super::prompt_line_from(&mut Cursor::new(Vec::new()), &mut Vec::new(), "Titre ");
        let message =
            format!("{:#}", result.err().context("une entrée vide met fin à la question")?);
        assert!(message.contains("saisie interrompue"), "{message}");
        assert!(
            !message.contains("nemo"),
            "le message ne renvoie vers aucune commande : {message}"
        );
        Ok(())
    }

    #[test]
    fn key_reader_is_not_created_without_raw_key_capability() -> Result<()> {
        // Terminal `dumb` : aucun appel à `stty`, le parcours numéroté prend le relais.
        assert!(super::FunctionKeyReader::try_new_with(false)?.is_none());
        Ok(())
    }

    #[test]
    fn json_and_no_interactive_always_forbid_questions() {
        assert!(!super::can_ask(true, false));
        assert!(!super::can_ask(false, true));
        assert!(!super::can_ask(true, true));
    }

    #[test]
    fn decodes_all_xterm_function_key_sequences() {
        let cases = [
            (&b"11~"[..], 1),
            (&b"12~"[..], 2),
            (&b"13~"[..], 3),
            (&b"14~"[..], 4),
            (&b"15~"[..], 5),
            (&b"17~"[..], 6),
            (&b"18~"[..], 7),
            (&b"19~"[..], 8),
            (&b"20~"[..], 9),
            (&b"21~"[..], 10),
            (&b"23~"[..], 11),
            (&b"24~"[..], 12),
        ];
        for (sequence, expected) in cases {
            assert_eq!(decode_csi_sequence(sequence), TerminalKey::Function(expected));
        }
    }

    #[test]
    fn non_selection_keys_keep_waiting_on_the_current_page() {
        for key in [
            TerminalKey::Timeout,
            TerminalKey::Enter,
            TerminalKey::Up,
            TerminalKey::Down,
            TerminalKey::Other(b'x'),
            TerminalKey::Function(10),
        ] {
            assert_eq!(function_key_choice_action(key, 0, 7, 0, 1), FunctionKeyChoiceAction::Wait,);
        }
    }

    #[test]
    fn function_key_choice_selects_the_option_on_the_current_page() {
        assert_eq!(
            function_key_choice_action(TerminalKey::Function(2), 10, 3, 1, 2),
            FunctionKeyChoiceAction::Select(11),
        );
    }

    #[test]
    fn function_key_choice_navigates_only_when_another_page_exists() {
        assert_eq!(
            function_key_choice_action(TerminalKey::Function(11), 10, 3, 1, 2),
            FunctionKeyChoiceAction::PreviousPage,
        );
        assert_eq!(
            function_key_choice_action(TerminalKey::Function(12), 0, 10, 0, 2),
            FunctionKeyChoiceAction::NextPage,
        );
        assert_eq!(
            function_key_choice_action(TerminalKey::Function(12), 10, 3, 1, 2),
            FunctionKeyChoiceAction::Wait,
        );
    }

    #[test]
    fn reads_function_keys_enter_and_escape_without_line_input() -> std::io::Result<()> {
        assert_eq!(read_terminal_key(&mut Cursor::new(b"\x1bOP"))?, TerminalKey::Function(1));
        assert_eq!(read_terminal_key(&mut Cursor::new(b"\x1b[24~"))?, TerminalKey::Function(12));
        assert_eq!(read_terminal_key(&mut Cursor::new(b"\r"))?, TerminalKey::Enter);
        assert_eq!(read_terminal_key(&mut Cursor::new(b"\x1b"))?, TerminalKey::Escape);
        assert_eq!(read_terminal_key(&mut Cursor::new(b"\x03"))?, TerminalKey::Interrupt);
        Ok(())
    }

    #[test]
    fn interrupt_and_escape_keys_map_to_different_actions() {
        assert_eq!(
            function_key_choice_action(TerminalKey::Interrupt, 0, 3, 0, 1),
            FunctionKeyChoiceAction::Interrupt,
        );
        assert_eq!(
            function_key_choice_action(TerminalKey::Escape, 0, 3, 0, 1),
            FunctionKeyChoiceAction::Cancel,
        );
    }

    /// Fait lire au choix les octets donnés, comme le terminal en mode brut.
    fn choice_from_bytes(bytes: &'static [u8]) -> Result<usize> {
        let mut input = Cursor::new(bytes);
        let options = ["Oui".to_owned(), "Plus tard".to_owned()];
        prompt_function_key_choice_with_reader("Accueil", &options, &mut || {
            read_terminal_key(&mut input).context("lecture")
        })
    }

    // La restauration du terminal (`stty`, `Drop` de `UnixTerminalMode`) a besoin d'un
    // vrai terminal : elle n'est pas testable sans lui, seule la lecture des touches l'est.
    #[test]
    fn ctrl_c_read_as_a_key_interrupts_and_is_not_a_cancellation() {
        let Err(error) = choice_from_bytes(b"\x03") else {
            panic!("Ctrl+C doit interrompre le choix");
        };
        assert!(error.is::<nemo_shutdown::Interrupted>(), "{error:#}");
        assert!(!error.is::<SelectionCancelled>());
    }

    #[test]
    fn escape_read_as_a_key_cancels_and_is_not_an_interruption() {
        let Err(error) = choice_from_bytes(b"\x1b") else {
            panic!("Échap doit annuler le choix");
        };
        assert!(error.is::<SelectionCancelled>(), "{error:#}");
        assert!(!error.is::<nemo_shutdown::Interrupted>());
    }

    #[test]
    fn a_function_key_read_in_the_loop_selects_its_option() -> Result<()> {
        assert_eq!(choice_from_bytes(b"\x1bOQ")?, 1);
        Ok(())
    }

    #[test]
    fn a_question_needs_a_terminal_on_input_and_output() {
        assert!(super::can_ask_given(false, false, true));
        assert!(!super::can_ask_given(false, false, false));
        assert!(!super::can_ask_given(true, false, true));
        assert!(!super::can_ask_given(false, true, true));
    }

    /// Les confirmations passent toutes par `can_ask` : tester seulement l'entrée standard
    /// laisserait la question partir dans un fichier quand la sortie est redirigée.
    #[test]
    fn commands_never_decide_to_ask_from_the_input_alone() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cli");
        // Ces deux usages n'écrivent aucune question sur la sortie standard : la saisie masquée
        // passe par le terminal de contrôle, et l'ouverture d'une application n'en pose pas.
        let allowed = ["dispatch/exchange.rs", "dispatch/transcript.rs"];
        for directory in ["dispatch", "dependency_commands", "configuration"] {
            let mut stack = vec![source.join(directory)];
            while let Some(path) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&path) else {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let relative = path.strip_prefix(&source).unwrap_or(&path);
                    let relative = relative.to_string_lossy().replace('\\', "/");
                    if allowed.contains(&relative.as_str()) {
                        continue;
                    }
                    for (number, line) in text.lines().enumerate() {
                        assert!(
                            !(line.contains("stdin().is_terminal()")
                                && !text.contains("stdout().is_terminal()")),
                            "{relative}:{} teste seulement l'entrée standard : utilise `can_ask`",
                            number + 1
                        );
                    }
                    continue;
                };
                stack.extend(entries.filter_map(Result::ok).map(|entry| entry.path()));
            }
        }
    }
}
