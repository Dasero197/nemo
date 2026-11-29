param(
    [string]$Destination = "",
    [string]$BinaryPath,
    [string]$Version = "v1.9.5",
    [string]$Repository = "ggml-org/whisper.cpp",
    [string]$BuildTarget = "whisper-cli"
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
    throw "LOCALAPPDATA n'est pas défini ; impossible de choisir le cache de compilation."
}
if ($Version -notmatch '^v?[A-Za-z0-9][A-Za-z0-9._-]*$' -or
    $Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or
    $BuildTarget -notmatch '^[A-Za-z0-9_-]+$') {
    throw "La version, le dépôt ou la cible whisper.cpp est invalide."
}

foreach ($program in @("git", "cmake")) {
    if (-not (Get-Command $program -ErrorAction SilentlyContinue)) {
        throw "Dépendance manquante : $program. Installe-la puis relance nemo deps install --needed."
    }
}

$programFilesX86 = [Environment]::GetFolderPath([Environment+SpecialFolder]::ProgramFilesX86)
if ([string]::IsNullOrWhiteSpace($programFilesX86)) {
    throw "Impossible de localiser Program Files (x86) pour vérifier Visual Studio."
}
$vswhere = Join-Path $programFilesX86 "Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) {
    throw "Visual Studio Build Tools avec le workload Desktop development with C++ est requis pour compiler whisper.cpp."
}
$vsInstall = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace(($vsInstall | Select-Object -First 1))) {
    throw "Les outils C++ x64 de Visual Studio sont absents. Installe le workload Desktop development with C++."
}

if ([string]::IsNullOrWhiteSpace($Destination)) {
    $Destination = Join-Path $env:LOCALAPPDATA "Programs\Nemo"
}
$cacheRoot = Join-Path $env:LOCALAPPDATA "Nemo\Nemo\cache"
$sourceDirectory = Join-Path $cacheRoot "src\whisper.cpp-$Version"
$installDirectory = if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    [IO.Path]::GetFullPath($Destination)
} else {
    Split-Path -Parent ([IO.Path]::GetFullPath($BinaryPath))
}
if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $installedBinary = Join-Path $installDirectory "$BuildTarget.exe"
} else {
    $installedBinary = [IO.Path]::GetFullPath($BinaryPath)
}

$expectedRemotes = @(
    "https://github.com/$Repository.git",
    "https://github.com/$Repository",
    "git@github.com:$Repository.git",
    "git@github.com:$Repository",
    "ssh://git@github.com/$Repository.git"
)
if (Test-Path -LiteralPath $sourceDirectory) {
    $sourceItem = Get-Item -LiteralPath $sourceDirectory -Force
    if (($sourceItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Le répertoire source ne doit pas être un lien ou point de reparse : $sourceDirectory"
    }
    if (-not (Test-Path -LiteralPath (Join-Path $sourceDirectory ".git"))) {
        throw "Le chemin source existe mais ne contient pas un dépôt Git : $sourceDirectory"
    }
    $trackedChanges = (& git -C $sourceDirectory status --porcelain --untracked-files=no)
    if ($LASTEXITCODE -ne 0 -or $trackedChanges) {
        throw "Le dépôt whisper.cpp contient des modifications suivies : $sourceDirectory"
    }
    $remote = (& git -C $sourceDirectory remote get-url origin)
    if ($LASTEXITCODE -ne 0 -or $expectedRemotes -notcontains $remote.Trim()) {
        throw "Le dépôt source existant ne correspond pas à $Repository : $remote"
    }
    & git -C $sourceDirectory fetch --tags --force
    if ($LASTEXITCODE -ne 0) { throw "Impossible de récupérer les tags whisper.cpp." }
    & git -C $sourceDirectory checkout --detach $Version
    if ($LASTEXITCODE -ne 0) { throw "Impossible de sélectionner whisper.cpp $Version." }
    & git -C $sourceDirectory submodule update --init --recursive
    if ($LASTEXITCODE -ne 0) { throw "Impossible de récupérer les sous-modules whisper.cpp." }
} else {
    New-Item -ItemType Directory -Path (Split-Path -Parent $sourceDirectory) -Force | Out-Null
    & git clone --depth 1 --branch $Version --recurse-submodules "https://github.com/$Repository.git" $sourceDirectory
    if ($LASTEXITCODE -ne 0) {
        throw "Impossible de récupérer whisper.cpp $Version depuis GitHub."
    }
}

$currentTag = (& git -C $sourceDirectory describe --tags --exact-match HEAD 2>$null)
if ($LASTEXITCODE -ne 0 -or $currentTag.Trim() -ne $Version) {
    throw "Le checkout ne correspond pas au tag attendu $Version."
}

$buildDirectory = Join-Path $sourceDirectory "build"
& cmake -S $sourceDirectory -B $buildDirectory -DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=ON
if ($LASTEXITCODE -ne 0) { throw "Configuration CMake de whisper.cpp échouée." }
& cmake --build $buildDirectory --target $BuildTarget --config Release --parallel
if ($LASTEXITCODE -ne 0) {
    throw "Compilation échouée. Vérifie le workload C++ de Visual Studio."
}

$builtBinary = Get-ChildItem -LiteralPath (Join-Path $buildDirectory "bin") `
    -Filter "$BuildTarget.exe" -File -Recurse -ErrorAction SilentlyContinue |
    Select-Object -First 1
if (-not $builtBinary) {
    throw "La compilation n'a pas produit $BuildTarget.exe dans $buildDirectory."
}
New-Item -ItemType Directory -Path $installDirectory -Force | Out-Null
if (Test-Path -LiteralPath $installedBinary) {
    $targetItem = Get-Item -LiteralPath $installedBinary -Force
    if (($targetItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Le binaire cible est un lien ou point de reparse et ne sera pas remplacé : $installedBinary"
    }
}
$temporaryBinary = Join-Path $installDirectory (".$BuildTarget-" + [guid]::NewGuid() + ".tmp")
try {
    Copy-Item -LiteralPath $builtBinary.FullName -Destination $temporaryBinary
    Move-Item -LiteralPath $temporaryBinary -Destination $installedBinary -Force
} finally {
    if (Test-Path -LiteralPath $temporaryBinary) {
        Remove-Item -LiteralPath $temporaryBinary -Force
    }
}
Write-Output "whisper-cli installé : $installedBinary"
& $installedBinary --version
if ($LASTEXITCODE -ne 0) { throw "whisper-cli installé mais sa vérification a échoué." }
Write-Output "Compilation terminée ; le modèle Whisper est téléchargé séparément par Nemo lorsque le plan d’installation le demande."
