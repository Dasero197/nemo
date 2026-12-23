<#
.SYNOPSIS
Lance Nemo depuis ce checkout, avec éventuellement le worker faster-whisper d'un checkout séparé.

.DESCRIPTION
Équivalent PowerShell de scripts/start-from-source.sh. La variable
NEMO_FASTER_WHISPER_WORKER_BIN n'est posée que le temps du lancement de Nemo :
la valeur d'origine est rétablie à la sortie, même en cas d'erreur.

.PARAMETER WorkerSource
Dépôt source du worker (environnement .venv déjà préparé).

.PARAMETER WorkerBin
Exécutable worker explicite ; incompatible avec -WorkerSource.

.PARAMETER SetupWorker
Exécute scripts/setup-dev.ps1 dans le dépôt worker avant le lancement.

.PARAMETER NemoArguments
Arguments transmis à Nemo, séparés par des virgules. Une option qui commence par
des tirets se met entre apostrophes.

.EXAMPLE
.\scripts\start-from-source.ps1 -WorkerSource ..\nemo-faster-whisper-worker -SetupWorker -NemoArguments doctor

.EXAMPLE
.\scripts\start-from-source.ps1 -NemoArguments doctor,'--json'
#>
[CmdletBinding()]
param(
    [string]$WorkerSource,
    [string]$WorkerBin,
    [switch]$SetupWorker,
    [string[]]$NemoArguments = @()
)

$ErrorActionPreference = 'Stop'
$RootDir = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

function Test-NonEmptyFile([string]$Path) {
    return (Test-Path -LiteralPath $Path -PathType Leaf) -and ((Get-Item -LiteralPath $Path).Length -gt 0)
}

if ($SetupWorker -and -not $WorkerSource) {
    throw '-SetupWorker nécessite -WorkerSource.'
}
if ($WorkerSource -and $WorkerBin) {
    throw '-WorkerSource et -WorkerBin sont mutuellement exclusifs.'
}

if ($WorkerSource) {
    if (-not (Test-Path -LiteralPath $WorkerSource -PathType Container)) {
        throw "dépôt worker introuvable : $WorkerSource"
    }
    $WorkerRoot = (Resolve-Path -LiteralPath $WorkerSource).Path
    if (-not (Test-Path -LiteralPath (Join-Path $WorkerRoot 'pyproject.toml') -PathType Leaf)) {
        throw 'pyproject.toml absent du dépôt worker.'
    }
    $LockFile = Join-Path $WorkerRoot 'uv.lock'
    if (-not $SetupWorker -and -not (Test-NonEmptyFile $LockFile)) {
        throw 'uv.lock absent ou vide ; utilise -SetupWorker pour initialiser le dépôt.'
    }
    if ($SetupWorker) {
        $SetupScript = Join-Path $WorkerRoot 'scripts/setup-dev.ps1'
        if (-not (Test-Path -LiteralPath $SetupScript -PathType Leaf)) {
            throw 'scripts/setup-dev.ps1 absent du dépôt worker.'
        }
        & $SetupScript
        if ($LASTEXITCODE -ne 0) { throw "la préparation du worker a échoué (code $LASTEXITCODE)." }
        if (-not (Test-NonEmptyFile $LockFile)) {
            throw "scripts/setup-dev.ps1 n'a pas produit un uv.lock valide."
        }
    }
    $WorkerBin = Join-Path $WorkerRoot '.venv/Scripts/nemo-faster-whisper-worker.exe'
    if (-not (Test-Path -LiteralPath $WorkerBin)) {
        throw "worker de développement absent : $WorkerBin (utilise -SetupWorker)."
    }
}

if ($WorkerBin) {
    if (-not (Test-Path -LiteralPath $WorkerBin -PathType Leaf)) {
        throw "exécutable worker introuvable : $WorkerBin"
    }
    $WorkerItem = Get-Item -LiteralPath $WorkerBin -Force
    if ($WorkerItem.LinkType) {
        throw "le worker doit être un fichier régulier non symbolique : $WorkerBin"
    }
    $WorkerBin = $WorkerItem.FullName
    & $WorkerBin --version *> $null
    if ($LASTEXITCODE -ne 0) { throw 'le worker ne répond pas à --version.' }
    & $WorkerBin --capabilities --json *> $null
    if ($LASTEXITCODE -ne 0) { throw 'le worker ne répond pas au contrat --capabilities --json.' }
    & $WorkerBin --diagnostics --json *> $null
    if ($LASTEXITCODE -ne 0) { throw 'les diagnostics du worker signalent un runtime de développement incomplet.' }
    Write-Host "Worker faster-whisper source : $WorkerBin"
}
elseif ($env:NEMO_FASTER_WHISPER_WORKER_BIN) {
    Write-Host "Worker faster-whisper explicite : $env:NEMO_FASTER_WHISPER_WORKER_BIN"
}
else {
    Write-Host 'Aucun override worker ; Nemo utilisera sa résolution normale.'
}

# La variable ne vit que le temps du lancement : le script s'exécute dans la
# session de l'appelant, où elle resterait sinon posée pour tous les `nemo` suivants.
$PreviousWorkerBin = $env:NEMO_FASTER_WHISPER_WORKER_BIN
$ExitCode = 1
try {
    if ($WorkerBin) { $env:NEMO_FASTER_WHISPER_WORKER_BIN = $WorkerBin }
    # Le dossier d'appel est conservé : les chemins relatifs passés à Nemo restent ceux de l'utilisateur.
    & cargo run --manifest-path (Join-Path $RootDir 'Cargo.toml') --bin nemo -- @NemoArguments
    $ExitCode = $LASTEXITCODE
}
finally {
    if ($null -eq $PreviousWorkerBin) {
        Remove-Item Env:NEMO_FASTER_WHISPER_WORKER_BIN -ErrorAction SilentlyContinue
    }
    else {
        $env:NEMO_FASTER_WHISPER_WORKER_BIN = $PreviousWorkerBin
    }
}
exit $ExitCode
