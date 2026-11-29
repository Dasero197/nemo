param(
    [ValidateSet("base", "base-q5_1", "small", "small-q5_1")]
    [string]$Model = "small",
    [string]$Filename,
    [string]$Repository = "ggerganov/whisper.cpp",
    [string]$Revision = "fb5ed9369c26eaf08392504d8446da431e0fffb9",
    [string]$Sha256 = "",
    [string]$DestinationPath
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
    throw "LOCALAPPDATA n'est pas défini ; impossible de choisir le cache du modèle."
}
if ([string]::IsNullOrWhiteSpace($Filename)) { $Filename = "ggml-$Model.bin" }
if ($Filename -notmatch '^[A-Za-z0-9._-]+$' -or
    $Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or
    $Revision -notmatch '^[A-Za-z0-9._-]+$' -or
    (-not [string]::IsNullOrWhiteSpace($Sha256) -and $Sha256 -notmatch '^[A-Fa-f0-9]{64}$')) {
    throw "La révision, le dépôt, le nom ou le SHA-256 du modèle est invalide."
}
if ([string]::IsNullOrWhiteSpace($Sha256) -and $Model -eq "small" -and $Revision -eq "fb5ed9369c26eaf08392504d8446da431e0fffb9") {
    $Sha256 = "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b"
}

if ([string]::IsNullOrWhiteSpace($DestinationPath)) {
    $modelDirectory = Join-Path $env:LOCALAPPDATA "Nemo\Nemo\cache\models\whisper"
    $modelPath = Join-Path $modelDirectory $Filename
} else {
    $modelPath = [IO.Path]::GetFullPath($DestinationPath)
    $modelDirectory = Split-Path -Parent $modelPath
}
if ([string]::IsNullOrWhiteSpace($modelDirectory)) {
    throw "Le chemin cible doit désigner un fichier dans un répertoire."
}
New-Item -ItemType Directory -Path $modelDirectory -Force | Out-Null
if (Test-Path -LiteralPath $modelPath) {
    throw "Le modèle existe déjà et ne sera pas écrasé : $modelPath"
}

$temporaryPath = Join-Path $modelDirectory (".ggml-$Model-" + [guid]::NewGuid() + ".partial")
try {
    $url = "https://huggingface.co/$Repository/resolve/$Revision/$Filename"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $temporaryPath
    $item = Get-Item -LiteralPath $temporaryPath
    if ($item.Length -lt 1MB) {
        throw "Le fichier reçu est trop petit pour être un modèle Whisper : $($item.Length) octets."
    }
    if (-not [string]::IsNullOrWhiteSpace($Sha256)) {
        $actual = (Get-FileHash -LiteralPath $temporaryPath -Algorithm SHA256).Hash.ToLowerInvariant()
        $expected = $Sha256.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "SHA-256 incorrect pour le modèle reçu. Attendu : $expected ; reçu : $actual"
        }
    }
    # Move without -Force: if another process created the destination, fail safely.
    [IO.File]::Move($temporaryPath, $modelPath)
} finally {
    if (Test-Path -LiteralPath $temporaryPath) {
        Remove-Item -LiteralPath $temporaryPath -Force
    }
}

Write-Output "Modèle Whisper installé : $modelPath"
Write-Output "Source : https://huggingface.co/$Repository/tree/$Revision"
if (-not [string]::IsNullOrWhiteSpace($Sha256)) {
    Write-Output "SHA-256 vérifié : $($Sha256.ToLowerInvariant())"
} else {
    Get-FileHash -LiteralPath $modelPath -Algorithm SHA256 |
        ForEach-Object { Write-Output "SHA-256 : $($_.Hash)" }
}
