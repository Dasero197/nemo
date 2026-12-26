//! Chiffrement facultatif par phrase secrète (format age standard) et code de contrôle.
//!
//! Un package chiffré est un fichier age (`age-encryption.org/v1`) dont le contenu clair est
//! l'archive tar+zstd ordinaire. Le chiffrement est authentifié : sans la phrase secrète, on
//! ne peut ni lire le package ni le modifier sans que la lecture échoue. L'outil `age` le
//! déchiffre aussi (`age -d`).
//!
//! Le code de contrôle est dérivé du SHA-256 du fichier tel qu'il est transmis. Transmis par
//! un autre canal que le package, il permet à l'importateur de vérifier qu'il a reçu
//! exactement le fichier produit.
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

pub use age::secrecy::SecretString;

use crate::{PackageError, PackageResult};

/// Début de tout fichier age.
const AGE_MAGIC: &[u8] = b"age-encryption.org/v1\n";
/// Alphabet Crockford base32 : sans I, L, O ni U, donc sans confusion à la lecture.
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Facteur de travail scrypt (log2 N) des packages écrits : celui de l'outil
/// `age`, environ 256 Mio de mémoire, identique quelle que soit la machine.
pub const DEFAULT_WORK_FACTOR: u8 = 18;
/// Facteur de travail maximal accepté à la lecture (environ 1 Gio de mémoire) :
/// un package forgé ne peut pas épuiser la mémoire avant la vérification de
/// la phrase secrète, et un package écrit par Nemo s'ouvre sur toute machine.
pub const MAX_WORK_FACTOR: u8 = 20;

/// Chiffrement demandé à l'écriture.
#[derive(Clone)]
pub struct PackageEncryption {
    pub passphrase: SecretString,
    /// Facteur de travail scrypt (log2 N), borné par [`MAX_WORK_FACTOR`].
    /// `None` : [`DEFAULT_WORK_FACTOR`].
    pub work_factor: Option<u8>,
}

impl std::fmt::Debug for PackageEncryption {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PackageEncryption")
            .field("passphrase", &"<masquée>")
            .field("work_factor", &self.work_factor)
            .finish()
    }
}

/// Indique si le fichier est un package chiffré.
pub fn is_encrypted(path: &Path) -> PackageResult<bool> {
    let mut head = [0_u8; AGE_MAGIC.len()];
    let mut file = File::open(path)?;
    let mut read = 0;
    while read < head.len() {
        let count = file.read(&mut head[read..])?;
        if count == 0 {
            return Ok(false);
        }
        read = read.saturating_add(count);
    }
    Ok(head == AGE_MAGIC)
}

/// Code de contrôle lisible du SHA-256 d'un package : 80 bits en base32 Crockford,
/// par exemple `7K2M-9QXD-4HRT-0BCZ`.
#[must_use]
pub fn check_code(sha256: &str) -> String {
    let bytes = hex::decode(sha256).unwrap_or_default();
    let mut bits = 0_u32;
    let mut pending = 0_u32;
    let mut symbols = String::with_capacity(19);
    for byte in bytes.iter().take(10) {
        bits = (bits << 8) | u32::from(*byte);
        pending = pending.saturating_add(8);
        while pending >= 5 {
            pending -= 5;
            let index = usize::try_from((bits >> pending) & 0x1f).unwrap_or(0);
            if symbols.len() % 5 == 4 {
                symbols.push('-');
            }
            symbols.push(char::from(CROCKFORD[index]));
        }
        bits &= (1 << pending) - 1;
    }
    symbols
}

/// Tiret de n'importe quelle forme : trait d'union Unicode, insécable, demi-cadratin, cadratin,
/// signe moins, variantes de petite taille ou pleine chasse.
const fn is_dash(character: char) -> bool {
    matches!(
        character,
        '-' | '\u{058a}' | '\u{05be}' | '\u{1806}' | '\u{2010}'
            ..='\u{2015}'
                | '\u{2212}'
                | '\u{2e3a}'
                | '\u{2e3b}'
                | '\u{fe58}'
                | '\u{fe63}'
                | '\u{ff0d}'
    )
}

/// Forme de comparaison d'un code de contrôle : formes de compatibilité Unicode ramenées à
/// l'ASCII (lettres et chiffres pleine chasse), sans espace de forme quelconque (insécable
/// comprise), sans tiret de forme quelconque, sans caractère invisible (largeur nulle,
/// marques de direction), puis casse ignorée et confusions courantes (O→0, I/L→1).
fn code_key(value: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    value
        .nfkc()
        .filter(|character| {
            !character.is_whitespace()
                && !is_dash(*character)
                && !nemo_redact::is_without_glyph(*character)
        })
        .map(|character| match character.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

/// Compare un code saisi au code attendu, en tolérant casse, espaces et tirets de toute
/// forme (insécables, Unicode), caractères invisibles ajoutés par un copier-coller et les
/// confusions courantes (O→0, I/L→1).
#[must_use]
pub fn check_code_matches(expected: &str, input: &str) -> bool {
    let expected = code_key(expected);
    !expected.is_empty() && expected == code_key(input)
}

/// Code rendu sans ambiguïté pour un message : tout caractère hors ASCII imprimable est
/// écrit en `\u{...}`, pour qu'un tiret ou une espace d'une autre forme se voie.
#[must_use]
pub fn displayable_code(value: &str) -> String {
    use std::fmt::Write as _;
    let mut shown = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_ascii_graphic() || character == ' ' {
            shown.push(character);
        } else {
            let _ = write!(shown, "\\u{{{:04X}}}", u32::from(character));
        }
    }
    shown
}

/// Destination d'écriture : directe, ou chiffrée par age.
pub(crate) enum OutputSink<W: Write> {
    Plain(W),
    Encrypted(age::stream::StreamWriter<W>),
}

impl<W: Write> OutputSink<W> {
    pub(crate) fn new(writer: W, encryption: Option<&PackageEncryption>) -> PackageResult<Self> {
        let Some(encryption) = encryption else {
            return Ok(Self::Plain(writer));
        };
        let mut recipient = age::scrypt::Recipient::new(encryption.passphrase.clone());
        recipient.set_work_factor(
            encryption.work_factor.unwrap_or(DEFAULT_WORK_FACTOR).min(MAX_WORK_FACTOR),
        );
        let encryptor =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                .map_err(|error| {
                    PackageError::invalid(format!("chiffrement impossible : {error}"))
                })?;
        Ok(Self::Encrypted(encryptor.wrap_output(writer)?))
    }

    /// Termine le chiffrement éventuel et rend l'écrivain sous-jacent.
    pub(crate) fn finish(self) -> io::Result<W> {
        match self {
            Self::Plain(writer) => Ok(writer),
            Self::Encrypted(writer) => writer.finish(),
        }
    }
}

impl<W: Write> Write for OutputSink<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(writer) => writer.write(buffer),
            Self::Encrypted(writer) => writer.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(writer) => writer.flush(),
            Self::Encrypted(writer) => writer.flush(),
        }
    }
}

/// Ouvre le flux clair d'un package : tel quel, ou déchiffré avec la phrase secrète.
pub(crate) fn plaintext<'a, R: Read + 'a>(
    input: R,
    encrypted: bool,
    passphrase: Option<&SecretString>,
) -> PackageResult<Box<dyn Read + 'a>> {
    if !encrypted {
        return Ok(Box::new(input));
    }
    let passphrase = passphrase.ok_or(PackageError::PassphraseRequired)?;
    let decryptor = age::Decryptor::new(input).map_err(decrypt_error)?;
    if !decryptor.is_scrypt() {
        return Err(PackageError::invalid(
            "package chiffré pour des destinataires : seule une phrase secrète est prise en charge",
        ));
    }
    let mut identity = age::scrypt::Identity::new(passphrase.clone());
    identity.set_max_work_factor(MAX_WORK_FACTOR);
    let reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(decrypt_error)?;
    Ok(Box::new(reader))
}

fn decrypt_error(error: age::DecryptError) -> PackageError {
    match error {
        age::DecryptError::NoMatchingKeys
        | age::DecryptError::DecryptionFailed
        | age::DecryptError::KeyDecryptionFailed => PackageError::WrongPassphrase,
        age::DecryptError::ExcessiveWork { .. } => {
            PackageError::Limit("facteur de travail du chiffrement anormalement élevé".to_owned())
        }
        age::DecryptError::Io(error) => PackageError::Io(error),
        other => PackageError::integrity(format!("en-tête de chiffrement invalide : {other}")),
    }
}
