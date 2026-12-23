[CmdletBinding()]
param(
    [string]$WorkerSource,
    [string]$WorkerBin,
    [switch]$SetupWorker,
    [string[]]$NemoArguments = @()
)

$ErrorActionPreference = 'Stop'
$RootDir = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

if ($SetupWorker -and -not $WorkerSource) {
    throw '-SetupWorker requires -WorkerSource.'
}
if ($WorkerSource -and $WorkerBin) {
    throw '-WorkerSource and -WorkerBin are mutually exclusive.'
}

if ($WorkerSource) {
    $WorkerRoot = (Resolve-Path $WorkerSource).Path
    if (-not (Test-Path (Join-Path $WorkerRoot 'pyproject.toml') -PathType Leaf)) {
        throw 'pyproject.toml is missing from the worker repository.'
    }
    if (-not $SetupWorker -and -not (Test-Path (Join-Path $WorkerRoot 'uv.lock') -PathType Leaf)) {
        throw 'uv.lock is missing; use -SetupWorker to initialize the worker repository.'
    }
    if ($SetupWorker) {
        $SetupScript = Join-Path $WorkerRoot 'scripts/setup-dev.ps1'
        if (-not (Test-Path $SetupScript -PathType Leaf)) {
            throw 'scripts/setup-dev.ps1 is missing; apply the worker development tooling first.'
        }
        & $SetupScript
        if ($LASTEXITCODE -ne 0) { throw "Worker setup failed with exit code $LASTEXITCODE" }
        if (-not (Test-Path (Join-Path $WorkerRoot 'uv.lock') -PathType Leaf)) {
            throw 'scripts/setup-dev.ps1 did not create a valid uv.lock.'
        }
    }
    $WorkerBin = Join-Path $WorkerRoot '.venv/Scripts/nemo-faster-whisper-worker.exe'
}

if ($WorkerBin) {
    $WorkerBin = (Resolve-Path $WorkerBin).Path
    if (-not (Test-Path $WorkerBin -PathType Leaf)) {
        throw "Worker executable not found: $WorkerBin"
    }
    & $WorkerBin --version *> $null
    if ($LASTEXITCODE -ne 0) { throw 'Worker --version probe failed.' }
    & $WorkerBin --capabilities --json *> $null
    if ($LASTEXITCODE -ne 0) { throw 'Worker --capabilities --json probe failed.' }
    & $WorkerBin --diagnostics --json *> $null
    if ($LASTEXITCODE -ne 0) { throw 'Worker diagnostics reported an incomplete runtime.' }
    $env:NEMO_FASTER_WHISPER_WORKER_BIN = $WorkerBin
    Write-Host "Worker faster-whisper source: $WorkerBin"
}
elseif ($env:NEMO_FASTER_WHISPER_WORKER_BIN) {
    Write-Host "Worker faster-whisper override: $env:NEMO_FASTER_WHISPER_WORKER_BIN"
}
else {
    Write-Host 'No worker override; Nemo will use its normal worker discovery.'
}

# Le dossier d'appel est conserve : les chemins relatifs passes a Nemo restent ceux de l'utilisateur.
& cargo run --manifest-path (Join-Path $RootDir 'Cargo.toml') --bin nemo -- @NemoArguments
exit $LASTEXITCODE
