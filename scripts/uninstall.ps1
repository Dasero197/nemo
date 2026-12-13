param(
    [switch]$Yes,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

if (-not $env:LOCALAPPDATA -or -not $env:APPDATA) {
    throw "LOCALAPPDATA et APPDATA doivent être définis pour désinstaller Nemo."
}

$installDirectory = Join-Path $env:LOCALAPPDATA "Programs\Nemo"
$configDirectory = Join-Path $env:APPDATA "Nemo\Nemo\config"
$dataDirectory = Join-Path $env:APPDATA "Nemo\Nemo\data"
# defaults.json est toujours lu dans le dossier de données de l'application, même
# lorsque XDG_DATA_HOME déplace le reste des données.
$defaultsDirectory = $dataDirectory
$cacheDirectory = Join-Path $env:LOCALAPPDATA "Nemo\Nemo\cache"
# Ressources installées par Nemo (exécutables, modèles) : données locales.
$localDataDirectory = Join-Path $env:LOCALAPPDATA "Nemo\Nemo\data"

# Le binaire honore XDG_* sur toutes les plateformes lorsqu'ils sont définis et absolus :
# le désinstalleur doit nettoyer les mêmes emplacements.
function Get-XdgNemoDirectory([string]$Value) {
    if ($Value -and [IO.Path]::IsPathRooted($Value)) {
        return (Join-Path $Value "nemo")
    }
    return $null
}
$xdgConfig = Get-XdgNemoDirectory $env:XDG_CONFIG_HOME
$xdgData = Get-XdgNemoDirectory $env:XDG_DATA_HOME
$xdgCache = Get-XdgNemoDirectory $env:XDG_CACHE_HOME
if ($xdgConfig) { $configDirectory = $xdgConfig }
if ($xdgData) {
    $dataDirectory = $xdgData
    $localDataDirectory = $xdgData
}
if ($xdgCache) { $cacheDirectory = $xdgCache }
$nemoBinary = Join-Path $installDirectory "nemo.exe"
$whisperBinary = Join-Path $installDirectory "whisper-cli.exe"

# Refuse reparse points in managed roots or their known parents. This prevents
# the uninstaller from traversing a user-created junction into unrelated data.
$guardPaths = @(
    (Join-Path $env:APPDATA "Nemo"),
    (Join-Path $env:APPDATA "Nemo\Nemo"),
    $configDirectory,
    $dataDirectory,
    $defaultsDirectory,
    (Join-Path $env:LOCALAPPDATA "Programs"),
    $installDirectory,
    (Join-Path $env:LOCALAPPDATA "Nemo"),
    (Join-Path $env:LOCALAPPDATA "Nemo\Nemo"),
    $cacheDirectory,
    $localDataDirectory
)
foreach ($guardPath in $guardPaths) {
    if (Test-Path -LiteralPath $guardPath) {
        $guardItem = Get-Item -LiteralPath $guardPath -Force
        if (($guardItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Répertoire géré symbolique ou point de jonction refusé : $guardPath"
        }
    }
}

function Write-Plan {
    Write-Output "Désinstallation Nemo (Windows)"
    Write-Output "  SUPPRIMER fichier : $nemoBinary"
    Write-Output "  SUPPRIMER fichier : $whisperBinary"
    Write-Output "  SUPPRIMER dossier : $configDirectory"
    Write-Output "  SUPPRIMER fichier : $(Join-Path $defaultsDirectory 'defaults.json')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'logs')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $localDataDirectory 'resources')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'resources')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'runtime')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'dependency-scripts')"
    Write-Output "  SUPPRIMER dossier : $cacheDirectory"
    Write-Output "  RETIRER du PATH utilisateur : $installDirectory"
    Write-Output "  NETTOYER les identifiants Nemo des profils fournisseurs dans le trousseau système"
    $vaultDirectory = Join-Path $dataDirectory "vault"
    if (Test-Path -LiteralPath $vaultDirectory) {
        Write-Output "  PRÉSERVER vault : $vaultDirectory"
    }
    Write-Output "  PRÉSERVER tous les autres vaults et les outils système partagés"
}

function Remove-ManagedFile([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    $item = Get-Item -LiteralPath $Path -Force
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        Write-Warning "Lien symbolique ou point de jonction ignoré : $Path"
        return
    }
    if ($item.PSIsContainer) {
        Write-Warning "Chemin non fichier ignoré : $Path"
        return
    }
    Remove-Item -LiteralPath $Path -Force
    Write-Output "Supprimé : $Path"
}

function Remove-ManagedTree([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    $item = Get-Item -LiteralPath $Path -Force
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        Write-Warning "Lien symbolique ou point de jonction ignoré : $Path"
        return
    }
    if (-not $item.PSIsContainer) {
        Write-Warning "Chemin non dossier ignoré : $Path"
        return
    }

    # Descend explicitement sans jamais suivre les liens/jonctions rencontrés.
    foreach ($child in @(Get-ChildItem -LiteralPath $Path -Force -ErrorAction Stop)) {
        $childItem = Get-Item -LiteralPath $child.FullName -Force
        if (($childItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            Remove-Item -LiteralPath $childItem.FullName -Force
        } elseif ($childItem.PSIsContainer) {
            Remove-ManagedTree $childItem.FullName
        } else {
            Remove-Item -LiteralPath $childItem.FullName -Force
        }
    }
    Remove-Item -LiteralPath $Path -Force
    Write-Output "Supprimé : $Path"
}

function Remove-EmptyDirectory([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Container)) { return }
    $item = Get-Item -LiteralPath $Path -Force
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return }
    if (-not (Get-ChildItem -LiteralPath $Path -Force | Select-Object -First 1)) {
        Remove-Item -LiteralPath $Path -Force
    }
}

Write-Plan
if ($DryRun) {
    Write-Output "Prévisualisation uniquement : aucune modification effectuée."
    return
}

if (-not $Yes) {
    $answer = Read-Host "Cette opération supprime la configuration et le cache Nemo, mais conserve les vaults. Tape OUI pour continuer"
    if ($answer -cne "OUI") {
        Write-Output "Désinstallation annulée."
        return
    }
}

# Purge provider secrets before deleting their registry. Fail closed so a keyring
# failure never leaves an invisible credential after providers.toml is removed.
$providerRegistry = Join-Path $configDirectory "providers.toml"
if (Test-Path -LiteralPath $providerRegistry -PathType Leaf) {
    $registryItem = Get-Item -LiteralPath $providerRegistry -Force
    if (($registryItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Le registre fournisseurs est un lien ou point de jonction ; nettoyage du trousseau refusé."
    }
    if (-not (Test-Path -LiteralPath $nemoBinary -PathType Leaf)) {
        throw "Le registre fournisseurs existe mais nemo.exe est absent. Réinstalle Nemo puis relance la désinstallation pour nettoyer le trousseau."
    }
    $binaryItem = Get-Item -LiteralPath $nemoBinary -Force
    if (($binaryItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Le binaire Nemo est un lien ou point de jonction ; nettoyage du trousseau refusé."
    }
    & $nemoBinary config providers remove-all-credentials | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "Impossible de supprimer tous les identifiants du trousseau ; aucune donnée Nemo n'a été supprimée."
    }
    Write-Output "Identifiants des profils configurés retirés du trousseau système."
}

Remove-ManagedFile $nemoBinary
Remove-ManagedFile $whisperBinary
Remove-ManagedTree $configDirectory
Remove-ManagedFile (Join-Path $defaultsDirectory "defaults.json")
Remove-ManagedTree (Join-Path $dataDirectory "logs")
# Ressources installées par `nemo deps install` et modèles ASR, puis
# emplacements des versions antérieures.
Remove-ManagedTree (Join-Path $localDataDirectory "resources")
Remove-ManagedTree (Join-Path $dataDirectory "resources")
Remove-ManagedTree (Join-Path $dataDirectory "runtime")
Remove-ManagedTree (Join-Path $dataDirectory "dependency-scripts")
Remove-ManagedTree $cacheDirectory

# The default vault is dataDirectory\vault. Never recurse into dataDirectory itself.
Remove-EmptyDirectory $dataDirectory
if ($defaultsDirectory -ne $dataDirectory) { Remove-EmptyDirectory $defaultsDirectory }
Remove-EmptyDirectory (Join-Path $env:APPDATA "Nemo\Nemo")
Remove-EmptyDirectory (Join-Path $env:APPDATA "Nemo")
Remove-EmptyDirectory $installDirectory
Remove-EmptyDirectory (Join-Path $env:LOCALAPPDATA "Programs")
Remove-EmptyDirectory $localDataDirectory
Remove-EmptyDirectory (Join-Path $env:LOCALAPPDATA "Nemo\Nemo")
Remove-EmptyDirectory (Join-Path $env:LOCALAPPDATA "Nemo")

# Remove only Nemo's exact user PATH entry; preserve every other entry and its order.
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath) {
    $keptEntries = [Collections.Generic.List[string]]::new()
    foreach ($entry in ($userPath -split ';')) {
        if ([string]::IsNullOrWhiteSpace($entry)) {
            $keptEntries.Add($entry)
            continue
        }
        $candidate = $entry.Trim().Trim('"')
        $samePath = $false
        try {
            $normalized = [IO.Path]::GetFullPath($candidate).TrimEnd('\')
            $target = [IO.Path]::GetFullPath($installDirectory).TrimEnd('\')
            $samePath = [string]::Equals($normalized, $target, [StringComparison]::OrdinalIgnoreCase)
        } catch {
            $samePath = [string]::Equals($candidate.TrimEnd('\'), $installDirectory.TrimEnd('\'), [StringComparison]::OrdinalIgnoreCase)
        }
        if (-not $samePath) { $keptEntries.Add($entry) }
    }
    $newPath = $keptEntries -join ';'
    if ($newPath -ne $userPath) {
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        Write-Output "Entrée Nemo retirée du PATH utilisateur. Ouvre un nouveau terminal pour actualiser l'environnement."
    }
}

Write-Output "Désinstallation terminée. Les vaults Nemo ont été conservés."
