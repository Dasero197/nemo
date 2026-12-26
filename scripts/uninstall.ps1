param(
    [switch]$Yes,
    [switch]$DryRun,
    # Laisse les clés fournisseurs dans le trousseau système et les liste.
    [switch]$KeepCredentials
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
# Données IA de Nemo (usage, état d'exécution). Un vault a lui aussi un dossier
# ai : celui d'un dossier de données qui est lui-même un vault n'est jamais touché.
$dataAiDirectory = Join-Path $dataDirectory "ai"
$dataIsVault = Test-Path -LiteralPath (Join-Path $dataDirectory "nemo-vault.toml")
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

# Fichiers qui nomment des clés du trousseau : le registre fournisseurs, son
# ancien emplacement et les liaisons des clés, qui gardent aussi celles des
# profils et connexions supprimés.
$keyRecords = @(
    (Join-Path $configDirectory "ai\providers.toml"),
    (Join-Path $configDirectory "ai\credential-bindings.toml"),
    (Join-Path $configDirectory "providers.toml")
)
$hasKeyRecords = $false
foreach ($record in $keyRecords) {
    if (Test-Path -LiteralPath $record) {
        $recordItem = Get-Item -LiteralPath $record -Force
        if (($recordItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Registre fournisseurs symbolique ou point de jonction refusé : $record"
        }
        $hasKeyRecords = $true
    }
}

function Test-NemoBinary {
    if (-not (Test-Path -LiteralPath $nemoBinary -PathType Leaf)) { return $false }
    $binaryItem = Get-Item -LiteralPath $nemoBinary -Force
    return (($binaryItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -eq 0)
}

# Le désinstalleur ne doit ni interroger GitHub ni lancer l'accueil de Nemo.
$env:NEMO_NO_UPDATE_CHECK = '1'
$env:NEMO_NO_ONBOARDING = '1'

# Liste les clés de Nemo dans le trousseau, sans rien retirer.
$keysListed = $false
function Show-StoredKeys {
    & $nemoBinary --no-interactive config providers remove-all-credentials --dry-run --list-only
    if ($LASTEXITCODE -eq 0) {
        $script:keysListed = $true
    } else {
        Write-Warning "Les clés du trousseau n'ont pas pu être listées."
    }
}

function Write-Plan {
    Write-Output "Désinstallation Nemo (Windows)"
    Write-Output "  SUPPRIMER fichier : $nemoBinary"
    Write-Output "  SUPPRIMER fichier : $whisperBinary"
    Write-Output "  SUPPRIMER dossier : $configDirectory"
    Write-Output "  SUPPRIMER fichier : $(Join-Path $defaultsDirectory 'defaults.json')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $defaultsDirectory 'font-licenses')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'logs')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $localDataDirectory 'resources')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'resources')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'runtime')"
    Write-Output "  SUPPRIMER dossier : $(Join-Path $dataDirectory 'dependency-scripts')"
    if (-not $dataIsVault) {
        Write-Output "  SUPPRIMER dossier : $dataAiDirectory"
    }
    Write-Output "  SUPPRIMER dossier : $cacheDirectory"
    Write-Output "  RETIRER du PATH utilisateur : $installDirectory"
    if ($hasKeyRecords -and $KeepCredentials) {
        Write-Output "  CONSERVER les clés fournisseurs Nemo du trousseau système (-KeepCredentials)"
    } elseif ($hasKeyRecords) {
        Write-Output "  RETIRER les clés fournisseurs Nemo du trousseau système"
    }
    $vaultDirectory = Join-Path $dataDirectory "vault"
    if (Test-Path -LiteralPath $vaultDirectory) {
        Write-Output "  PRÉSERVER vault : $vaultDirectory"
    }
    if ($dataIsVault) {
        Write-Output "  PRÉSERVER $dataAiDirectory : son dossier parent est un vault"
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
if ($hasKeyRecords) {
    if (Test-NemoBinary) {
        Write-Output ""
        Show-StoredKeys
    } elseif ($KeepCredentials) {
        Write-Warning "nemo.exe est absent : les clés que Nemo a pu ranger dans le trousseau (service « nemo ») ne peuvent pas être listées."
    } elseif ($DryRun) {
        Write-Warning "Le registre fournisseurs existe mais nemo.exe est absent : la désinstallation s'arrêtera avant de supprimer quoi que ce soit. Réinstalle Nemo, ou passe -KeepCredentials pour laisser les clés dans le trousseau."
    } else {
        # Sans le binaire, personne ne pourrait plus retirer ces clés : rien n'est supprimé.
        throw "Le registre fournisseurs existe mais nemo.exe est absent ou n'est pas un fichier régulier. Réinstalle Nemo puis relance la désinstallation, ou passe -KeepCredentials pour laisser les clés dans le trousseau."
    }
}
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

# Retire les clés avant leurs registres. Échec fermé : supprimer les registres
# puis le binaire laisserait dans le trousseau des clés que plus rien ne nomme.
if ($hasKeyRecords -and -not $KeepCredentials) {
    & $nemoBinary --yes --no-interactive config providers remove-all-credentials
    if ($LASTEXITCODE -ne 0) {
        throw "Des clés n'ont pas pu être retirées du trousseau ; aucune donnée Nemo n'a été supprimée. Relance quand le trousseau répond, ou passe -KeepCredentials pour les y laisser."
    }
}

Remove-ManagedFile $nemoBinary
Remove-ManagedFile $whisperBinary
Remove-ManagedTree $configDirectory
Remove-ManagedFile (Join-Path $defaultsDirectory "defaults.json")
Remove-ManagedTree (Join-Path $defaultsDirectory "font-licenses")
Remove-ManagedTree (Join-Path $dataDirectory "logs")
# Ressources installées par `nemo deps` et modèles ASR, puis
# emplacements des versions antérieures.
Remove-ManagedTree (Join-Path $localDataDirectory "resources")
Remove-ManagedTree (Join-Path $dataDirectory "resources")
Remove-ManagedTree (Join-Path $dataDirectory "runtime")
Remove-ManagedTree (Join-Path $dataDirectory "dependency-scripts")
if (-not $dataIsVault) { Remove-ManagedTree $dataAiDirectory }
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
if ($hasKeyRecords -and $KeepCredentials) {
    $listedNote = if ($keysListed) { ", listées plus haut" } else { "" }
    Write-Output "Les clés fournisseurs restent dans le trousseau système (service « nemo »)$listedNote. Nemo désinstallé ne les retire plus : supprime-les avec le Gestionnaire d'informations d'identification, ou réinstalle Nemo et lance ``nemo --yes config providers remove-all-credentials``."
}
