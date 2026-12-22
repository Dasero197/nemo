#!/usr/bin/env bash
# Refuse toute publication de fichier par renommage écrite à la main hors de
# `nemo-fs`. Une écriture de fichier passe par `nemo_fs::write_atomic` (fichier
# temporaire unique, fsync, droits, refus des liens). Les seuls renommages
# acceptés ailleurs sont listés ci-dessous, chacun avec sa raison et son nombre
# d'occurrences : déplacement d'un dossier entier, publication sans écrasement
# ou fixture de test. La liste ne peut que rétrécir : une entrée devenue
# inutile, ou dont le nombre baisse, doit être mise à jour.
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

command -v python3 >/dev/null 2>&1 || {
  printf 'ERREUR: python3 est requis pour vérifier les écritures atomiques.\n' >&2
  exit 1
}

python3 -I - <<'PY'
from pathlib import Path
import re
import sys

PATTERN = re.compile(r"\bfs::rename\(|\.persist(?:_noclobber)?\(")

MOVE_DIR = "déplace un dossier entier (staging puis bascule), hors du périmètre de write_atomic"
MOVE_DOWNLOAD = "déplace un fichier déjà téléchargé et vérifié dans son dossier de staging"
NO_CLOBBER = "publication sans écrasement : la destination ne doit jamais être remplacée"
FIXTURE = "fixture de test : publie un exécutable après chmod pour éviter ETXTBSY"

ALLOWED = {
    # Publication sans écrasement.
    "crates/nemo-core/src/publish.rs": (2, NO_CLOBBER + " (repli quand le lien physique échoue, puis copie entre deux volumes)"),
    "crates/nemo-cli/src/history/commands.rs": (1, NO_CLOBBER),
    "crates/nemo-cli/src/pdf_export/publish.rs": (1, NO_CLOBBER),
    "crates/nemo-package/src/writer.rs": (2, "archive .nemo-pack écrite en flux, publiée avec ou sans écrasement selon --force"),
    "crates/nemo-app/src/service/exchange/documents.rs": (2, "archive et documents écrits en flux puis publiés ; le contenu ne tient pas en mémoire"),
    "crates/nemo-deps/src/transfer/download.rs": (1, "téléchargement écrit en flux puis vérifié avant publication ; le contenu ne tient pas en mémoire"),
    "crates/nemo-vault/src/vault/files.rs": (2, "copie en flux d'un fichier importé avec son empreinte, et publication sans écrasement"),
    # Dossiers et fichiers déjà vérifiés.
    "crates/nemo-deps/src/store.rs": (7, MOVE_DIR),
    "crates/nemo-ai/src/operations/store.rs": (1, MOVE_DIR),
    "crates/nemo-asr/src/resources.rs": (1, "migration du dossier des ressources ASR vers son emplacement actuel"),
    "crates/nemo-asr/src/migration.rs": (1, "restaure le fichier qu'une version précédente a laissé de côté pendant une migration interrompue (Windows)"),
    "crates/nemo-asr/src/model_download.rs": (1, MOVE_DOWNLOAD),
    "crates/nemo-asr/src/auxiliary.rs": (1, MOVE_DOWNLOAD),
    "crates/nemo-media/src/voice_enhancement.rs": (1, MOVE_DOWNLOAD),
    # Fixtures de test.
    "crates/nemo-asr/src/faster_whisper.rs": (1, FIXTURE),
    "crates/nemo-media/src/ffmpeg.rs": (1, FIXTURE),
    "crates/nemo-asr/src/whisper_cpp/tests.rs": (1, FIXTURE),
    "crates/nemo-cli/src/pdf_export/tests.rs": (1, FIXTURE),
    "crates/nemo-cli/tests/e2e.rs": (1, FIXTURE),
}

found: dict[str, list[int]] = {}
for path in sorted(Path("crates").rglob("*.rs")):
    relative = path.as_posix()
    if relative.startswith("crates/nemo-fs/"):
        continue
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        code = line.split("//", 1)[0]
        if PATTERN.search(code):
            found.setdefault(relative, []).append(number)

errors = []
for relative, lines in found.items():
    allowed = ALLOWED.get(relative)
    where = ", ".join(f"{relative}:{line}" for line in lines)
    if allowed is None:
        errors.append(
            f"renommage hors de nemo-fs : {where}\n"
            "  -> écrire le fichier avec nemo_fs::write_atomic, ou ajouter l'entrée"
            " à scripts/check-atomic-writes.sh avec sa raison"
        )
    elif len(lines) > allowed[0]:
        errors.append(
            f"{relative} : {len(lines)} renommages pour {allowed[0]} autorisés ({where})"
        )
    elif len(lines) < allowed[0]:
        errors.append(
            f"{relative} : {len(lines)} renommages, la liste en autorise encore {allowed[0]} ;"
            " réduire l'entrée dans scripts/check-atomic-writes.sh"
        )
for relative in sorted(set(ALLOWED) - set(found)):
    errors.append(
        f"{relative} n'a plus de renommage : retirer son entrée de scripts/check-atomic-writes.sh"
    )

if errors:
    for error in errors:
        print(f"ERREUR: {error}", file=sys.stderr)
    sys.exit(1)

total = sum(len(lines) for lines in found.values())
print(f"Écritures atomiques vérifiées : {total} renommages listés hors de nemo-fs, aucun nouveau.")
PY
