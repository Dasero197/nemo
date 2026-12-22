$ErrorActionPreference = "Stop"

$uninstaller = Join-Path $PSScriptRoot "uninstall.ps1"
$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ("nemo-uninstall-test-" + [guid]::NewGuid())
$oldAppData = $env:APPDATA
$oldLocalAppData = $env:LOCALAPPDATA
$oldStubLog = $env:NEMO_STUB_LOG
$oldStubExit = $env:NEMO_STUB_PURGE_EXIT
$oldStubListExit = $env:NEMO_STUB_LIST_EXIT
$oldUserPath = [Environment]::GetEnvironmentVariable("Path", "User")
# Un script peut servir de nemo.exe factice hors Windows seulement : sous Windows,
# PowerShell 7 ne compile plus d'exécutable (Add-Type ne produit que des
# bibliothèques), donc les scénarios qui lancent le binaire n'y tournent pas.
$canRunStub = [Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

# Prépare une installation complète dans des APPDATA/LOCALAPPDATA neufs. Les
# registres de clés et le binaire sont créés par chaque scénario.
function New-Installation([string]$Name) {
    $root = Join-Path $tempRoot $Name
    $env:APPDATA = Join-Path $root "Roaming"
    $env:LOCALAPPDATA = Join-Path $root "Local"
    $projectDirectory = Join-Path $env:APPDATA "Nemo\Nemo"
    $paths = @{
        Install = Join-Path $env:LOCALAPPDATA "Programs\Nemo"
        Config  = Join-Path $projectDirectory "config"
        Data    = Join-Path $projectDirectory "data"
        Cache   = Join-Path $env:LOCALAPPDATA "Nemo\Nemo\cache"
        Vault   = Join-Path (Join-Path $projectDirectory "data") "vault"
        Log     = Join-Path $root "nemo-calls.log"
    }
    $paths.Binary = Join-Path $paths.Install "nemo.exe"
    $env:NEMO_STUB_LOG = $paths.Log
    $env:NEMO_STUB_PURGE_EXIT = $null
    $env:NEMO_STUB_LIST_EXIT = $null

    New-Item -ItemType Directory -Path $paths.Install, $paths.Config, (Join-Path $paths.Data "logs"), $paths.Vault, $paths.Cache -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $paths.Data "dependency-scripts"), (Join-Path $paths.Data "resources\typst\0.15.1"), (Join-Path $env:LOCALAPPDATA "Nemo\Nemo\data\resources\asr-models\faster-whisper\small\rev"), (Join-Path $paths.Data "runtime\asr") -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $paths.Config "defaults.toml") -Value "timezone = 'UTC'"
    foreach ($onboardingFile in "onboarding.toml", "onboarding.lock", "onboarding.toml.illisible-20261220T000000Z", ".onboarding.toml.123.abc.partial") {
        Set-Content -LiteralPath (Join-Path $paths.Config $onboardingFile) -Value "onboarding"
    }
    Set-Content -LiteralPath (Join-Path $paths.Data "defaults.json") -Value "{}"
    Set-Content -LiteralPath (Join-Path $paths.Data "logs\nemo-test.log") -Value "log"
    New-Item -ItemType Directory -Path (Join-Path $paths.Data "ai") -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $paths.Data "ai\usage.sqlite3") -Value "usage"
    Set-Content -LiteralPath (Join-Path $paths.Data "ai\runtime.sqlite3") -Value "runtime"
    Set-Content -LiteralPath (Join-Path $paths.Vault "keep.txt") -Value "vault data must survive"
    Set-Content -LiteralPath (Join-Path $paths.Cache "cache.bin") -Value "cache"
    Set-Content -LiteralPath (Join-Path $paths.Install "whisper-cli.exe") -Value "whisper binary"
    return $paths
}

function Add-ModernRegistry($Paths) {
    New-Item -ItemType Directory -Path (Join-Path $Paths.Config "ai") -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $Paths.Config "ai\providers.toml") -Value "providers = []"
    Set-Content -LiteralPath (Join-Path $Paths.Config "ai\credential-bindings.toml") -Value "version = 1"
}

# Binaire factice : note chaque appel au lieu de toucher au vrai trousseau.
function Add-StubBinary($Paths) {
    $stub = @'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$NEMO_STUB_LOG"
case "$*" in
  "--no-interactive config providers remove-all-credentials --dry-run --list-only")
    # Un trousseau qui ne répond pas : l'inventaire échoue sans rien lister.
    if [[ "${NEMO_STUB_LIST_EXIT:-0}" != 0 ]]; then exit "$NEMO_STUB_LIST_EXIT"; fi
    printf 'Clés de Nemo dans le trousseau : provider:stub\n' ;;
  "--no-interactive config providers remove-all-credentials --dry-run")
    # Sans --list-only, l'aperçu renvoie vers une commande Nemo : les désinstalleurs doivent l'éviter.
    printf 'Clés de Nemo dans le trousseau : provider:stub\n`nemo config providers remove-all-credentials --yes` les retirent.\n' ;;
  "--yes --no-interactive config providers remove-all-credentials")
    exit "${NEMO_STUB_PURGE_EXIT:-0}" ;;
  *) exit 64 ;;
esac
'@
    Set-Content -LiteralPath $Paths.Binary -Value $stub
    & chmod +x $Paths.Binary
}

function Test-PurgeCalled($Paths) {
    if (-not (Test-Path -LiteralPath $Paths.Log)) { return $false }
    return @(Get-Content -LiteralPath $Paths.Log) -contains "--yes --no-interactive config providers remove-all-credentials"
}

function Assert-Untouched($Paths, [string]$Scenario) {
    Assert-True (Test-Path -LiteralPath (Join-Path $Paths.Config "defaults.toml")) "$Scenario : la configuration a été supprimée"
    Assert-True (Test-Path -LiteralPath (Join-Path $Paths.Vault "keep.txt")) "$Scenario : le vault a été touché"
    Assert-True (Test-Path -LiteralPath $Paths.Cache) "$Scenario : le cache a été supprimé"
}

function Assert-Uninstalled($Paths, [string]$Scenario) {
    foreach ($onboardingFile in "onboarding.toml", "onboarding.lock", "onboarding.toml.illisible-20261220T000000Z", ".onboarding.toml.123.abc.partial") {
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Config $onboardingFile))) "$Scenario : $onboardingFile subsiste"
    }
    Assert-True (-not (Test-Path -LiteralPath $Paths.Config)) "$Scenario : le dossier de configuration subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Data "defaults.json"))) "$Scenario : defaults.json subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Data "logs"))) "$Scenario : les logs subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Data "dependency-scripts"))) "$Scenario : les scripts utilitaires subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Data "resources"))) "$Scenario : les ressources installées subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA "Nemo\Nemo\data"))) "$Scenario : les ressources locales subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Data "runtime"))) "$Scenario : l'ancien runtime subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Data "ai"))) "$Scenario : les données IA subsistent"
    Assert-True (-not (Test-Path -LiteralPath $Paths.Cache)) "$Scenario : le cache subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA "Nemo\Nemo"))) "$Scenario : le dossier parent du cache subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $Paths.Install "whisper-cli.exe"))) "$Scenario : whisper-cli subsiste"
    Assert-True (-not (Test-Path -LiteralPath $Paths.Install)) "$Scenario : le dossier d'installation subsiste"
    Assert-True (Test-Path -LiteralPath (Join-Path $Paths.Vault "keep.txt")) "$Scenario : le vault a été supprimé"
}

function Assert-Refused($Paths, [string]$Scenario, [string[]]$Arguments) {
    $refused = $false
    try {
        & $uninstaller @Arguments | Out-Null
    }
    catch {
        $refused = $_.Exception.Message -like "*nemo.exe est absent*"
    }
    Assert-True $refused "$Scenario : la désinstallation n'a pas refusé de continuer sans nemo.exe"
    Assert-Untouched $Paths $Scenario
}

try {
    # Registre actuel sous ai\, sans nemo.exe : refus avant toute suppression,
    # aperçu qui l'annonce, puis départ possible en gardant les clés.
    $paths = New-Installation "modern-no-binary"
    Add-ModernRegistry $paths
    Assert-Refused $paths "registre ai\ sans nemo.exe" @("-Yes")
    $preview = & $uninstaller -DryRun 3>&1 | Out-String
    Assert-True ($preview -like "*RETIRER les clés fournisseurs*") "-DryRun n'annonce pas le retrait des clés"
    Assert-True ($preview -like "*la désinstallation s'arrêtera*") "-DryRun n'annonce pas le refus sans nemo.exe"
    Assert-Untouched $paths "-DryRun"
    $kept = & $uninstaller -Yes -KeepCredentials 3>&1 | Out-String
    Assert-True ($kept -like "*ne peuvent pas être listées*") "-KeepCredentials sans nemo.exe ne prévient pas"
    Assert-True ($kept -like "*restent dans le trousseau système (service « nemo »). *") "-KeepCredentials ne rappelle pas les clés laissées"
    Assert-Uninstalled $paths "-KeepCredentials sans nemo.exe"

    # Liaisons seules (profils supprimés) et ancien registre : même refus.
    $paths = New-Installation "bindings-only"
    New-Item -ItemType Directory -Path (Join-Path $paths.Config "ai") -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $paths.Config "ai\credential-bindings.toml") -Value "version = 1"
    Assert-Refused $paths "liaisons seules sans nemo.exe" @("-Yes")
    $paths = New-Installation "legacy-no-binary"
    Set-Content -LiteralPath (Join-Path $paths.Config "providers.toml") -Value "providers = []"
    Assert-Refused $paths "ancien registre sans nemo.exe" @("-Yes")

    # Aucun registre : nemo.exe n'est jamais lancé, le PATH utilisateur est nettoyé.
    $paths = New-Installation "no-registry"
    Set-Content -LiteralPath $paths.Binary -Value "nemo binary"
    $pathEntries = @($oldUserPath -split ';' | Where-Object { $_ })
    if ($pathEntries -notcontains $paths.Install) {
        [Environment]::SetEnvironmentVariable("Path", (@($pathEntries) + $paths.Install) -join ';', "User")
    }
    & $uninstaller -DryRun | Out-Null
    Assert-Untouched $paths "-DryRun sans registre"
    & $uninstaller -Yes | Out-Null
    Assert-Uninstalled $paths "sans registre"
    $remainingPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $stillRegistered = @($remainingPath -split ';' | Where-Object {
        $_ -and [string]::Equals(
            [IO.Path]::GetFullPath($_.Trim().Trim('"')).TrimEnd('\'),
            [IO.Path]::GetFullPath($paths.Install).TrimEnd('\'),
            [StringComparison]::OrdinalIgnoreCase
        )
    })
    Assert-True ($stillRegistered.Count -eq 0) "L'entrée Nemo subsiste dans le PATH utilisateur"

    # Dossier de données qui est lui-même un vault : son ai n'est jamais touché.
    $paths = New-Installation "data-is-vault"
    Set-Content -LiteralPath (Join-Path $paths.Data "nemo-vault.toml") -Value "version = 1"
    New-Item -ItemType Directory -Path (Join-Path $paths.Data "ai\runs\run-1") -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $paths.Data "ai\runs\run-1\manifest.json") -Value "run"
    $output = & $uninstaller -Yes | Out-String
    Assert-True ($output -like "*PRÉSERVER $(Join-Path $paths.Data 'ai') : son dossier parent est un vault*") "le ai d'un vault n'est pas annoncé comme préservé"
    Assert-True (Test-Path -LiteralPath (Join-Path $paths.Data "ai\runs\run-1\manifest.json")) "le ai d'un vault a été supprimé"

    if ($canRunStub) {
        # Registre actuel avec nemo.exe : les clés sont listées puis retirées.
        $paths = New-Installation "modern"
        Add-ModernRegistry $paths
        Add-StubBinary $paths
        $preview = & $uninstaller -DryRun | Out-String
        Assert-True ($preview -like "*provider:stub*") "-DryRun ne liste pas les clés du trousseau"
        Assert-True ($preview -notlike "*remove-all-credentials --yes*") "-DryRun renvoie vers une commande Nemo qui n'existera plus après la désinstallation"
        Assert-True (-not (Test-PurgeCalled $paths)) "-DryRun a retiré des clés"
        Assert-Untouched $paths "-DryRun"
        $removed = & $uninstaller -Yes | Out-String
        Assert-True (Test-PurgeCalled $paths) "le registre ai\ n'a pas déclenché le retrait des clés"
        Assert-True ($removed -like "*provider:stub*") "les clés retirées n'ont pas été listées avant"
        Assert-Uninstalled $paths "registre ai\"

        # Un retrait qui échoue arrête tout avant la moindre suppression.
        $paths = New-Installation "purge-fails"
        Add-ModernRegistry $paths
        Add-StubBinary $paths
        $env:NEMO_STUB_PURGE_EXIT = "1"
        $stopped = $false
        try { & $uninstaller -Yes | Out-Null } catch { $stopped = $_.Exception.Message -like "*aucune donnée Nemo n'a été supprimée*" }
        Assert-True $stopped "la désinstallation a continué malgré l'échec du retrait des clés"
        Assert-True (Test-Path -LiteralPath $paths.Binary) "échec du retrait : nemo.exe a été supprimé"
        Assert-Untouched $paths "échec du retrait"

        # -KeepCredentials laisse les clés, les liste et le dit à la fin.
        $paths = New-Installation "keep"
        Add-ModernRegistry $paths
        Add-StubBinary $paths
        $kept = & $uninstaller -Yes -KeepCredentials | Out-String
        Assert-True (-not (Test-PurgeCalled $paths)) "-KeepCredentials a retiré des clés"
        Assert-True ($kept -like "*CONSERVER les clés fournisseurs*") "-KeepCredentials n'est pas annoncé"
        Assert-True ($kept -like "*provider:stub*") "-KeepCredentials ne liste pas les clés laissées"
        Assert-True ($kept -like "*(service « nemo »), listées plus haut*") "-KeepCredentials ne rappelle pas les clés listées"
        Assert-Uninstalled $paths "-KeepCredentials"

        # Inventaire impossible (aucun trousseau ne répond) : avec -KeepCredentials, la
        # désinstallation va au bout, prévient et ne retire aucune clé.
        $paths = New-Installation "list-fails-keep"
        Add-ModernRegistry $paths
        Add-StubBinary $paths
        $env:NEMO_STUB_LIST_EXIT = "1"
        $kept = & $uninstaller -Yes -KeepCredentials 3>&1 | Out-String
        Assert-True (-not (Test-PurgeCalled $paths)) "-KeepCredentials a retiré des clés alors que l'inventaire échouait"
        Assert-True ($kept -like "*n'ont pas pu être listées*") "l'échec de l'inventaire des clés n'est pas signalé"
        Assert-True ($kept -like "*restent dans le trousseau système (service « nemo »). *") "-KeepCredentials ne rappelle pas les clés laissées après un inventaire en échec"
        Assert-Uninstalled $paths "inventaire en échec, clés gardées"

        # Sans -KeepCredentials, un inventaire en échec n'ouvre aucune porte de sortie :
        # le retrait reste tenté, et son échec arrête tout (échec fermé).
        $paths = New-Installation "list-fails-purge-fails"
        Add-ModernRegistry $paths
        Add-StubBinary $paths
        $env:NEMO_STUB_PURGE_EXIT = "1"
        $stopped = $false
        try { & $uninstaller -Yes 3>&1 | Out-Null } catch { $stopped = $_.Exception.Message -like "*aucune donnée Nemo n'a été supprimée*" }
        Assert-True $stopped "la désinstallation a continué sans trousseau et sans -KeepCredentials"
        Assert-True (Test-PurgeCalled $paths) "le retrait des clés n'a pas été tenté après un inventaire en échec"
        Assert-True (Test-Path -LiteralPath $paths.Binary) "inventaire en échec : nemo.exe a été supprimé"
        Assert-Untouched $paths "inventaire en échec, retrait en échec"
        $env:NEMO_STUB_LIST_EXIT = $null
        $env:NEMO_STUB_PURGE_EXIT = $null
    }

    Write-Output "Désinstallation Windows : tests réussis (clés retirées ou gardées sur demande, vaults préservés, résidus gérés supprimés)."
}
finally {
    [Environment]::SetEnvironmentVariable("Path", $oldUserPath, "User")
    $env:APPDATA = $oldAppData
    $env:LOCALAPPDATA = $oldLocalAppData
    $env:NEMO_STUB_LOG = $oldStubLog
    $env:NEMO_STUB_PURGE_EXIT = $oldStubExit
    $env:NEMO_STUB_LIST_EXIT = $oldStubListExit
    if (Test-Path -LiteralPath $tempRoot) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force
    }
}
