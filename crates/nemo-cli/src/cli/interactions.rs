use super::*;

pub(crate) fn prompt_line(prompt: &str) -> Result<String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_line_from(&mut input, &mut output, prompt)
}

/// Émet toute invite via le renderer partagé, puis lit une ligne sur le flux d'entrée fourni.
pub(crate) fn prompt_line_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<String> {
    super::output::render_paragraph_to(output, prompt, false, false)?;
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        bail!(
            "saisie interrompue ; la configuration n'est pas finalisée et pourra être reprise avec `nemo setup`"
        );
    }
    Ok(answer.trim().to_owned())
}

pub(crate) fn prompt_yes_no(prompt: &str) -> Result<bool> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_yes_no_from(&mut input, &mut output, prompt)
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
            _ => super::output::render_paragraph_to(
                output,
                "Répondez par oui ou non.",
                true,
                false,
            )?,
        }
    }
}
