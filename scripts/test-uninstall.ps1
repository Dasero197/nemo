$ErrorActionPreference = "Stop"

$uninstaller = Join-Path $PSScriptRoot "uninstall.ps1"
$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ("nemo-uninstall-test-" + [guid]::NewGuid())
$oldAppData = $env:APPDATA
$oldLocalAppData = $env:LOCALAPPDATA
$oldUserPath = [Environment]::GetEnvironmentVariable("Path", "User")

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

try {
    $env:APPDATA = Join-Path $tempRoot "Roaming"
    $env:LOCALAPPDATA = Join-Path $tempRoot "Local"

    $installDirectory = Join-Path $env:LOCALAPPDATA "Programs\Nemo"
    $projectDirectory = Join-Path $env:APPDATA "Nemo\Nemo"
    $configDirectory = Join-Path $projectDirectory "config"
    $dataDirectory = Join-Path $projectDirectory "data"
    $cacheDirectory = Join-Path $env:LOCALAPPDATA "Nemo\Nemo\cache"
    $vaultDirectory = Join-Path $dataDirectory "vault"

    New-Item -ItemType Directory -Path $installDirectory, $configDirectory, (Join-Path $dataDirectory "logs"), $vaultDirectory, $cacheDirectory -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $dataDirectory "dependency-scripts"), (Join-Path $dataDirectory "resources\typst\0.15.1"), (Join-Path $env:LOCALAPPDATA "Nemo\Nemo\data\resources\asr-models\faster-whisper\small\rev"), (Join-Path $dataDirectory "runtime\asr") -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $configDirectory "providers.toml") -Value "providers = []"
    Set-Content -LiteralPath (Join-Path $configDirectory "defaults.toml") -Value "timezone = 'UTC'"
    Set-Content -LiteralPath (Join-Path $dataDirectory "defaults.json") -Value "{}"
    Set-Content -LiteralPath (Join-Path $dataDirectory "logs\nemo-test.log") -Value "log"
    Set-Content -LiteralPath (Join-Path $vaultDirectory "keep.txt") -Value "vault data must survive"
    Set-Content -LiteralPath (Join-Path $cacheDirectory "cache.bin") -Value "cache"

    # Verify the fail-closed keyring guard without compiling an executable.
    # PowerShell 7's Add-Type intentionally emits libraries only; compiling a
    # ConsoleApplication here is unsupported on current hosted Windows runners.
    $providerRegistry = Join-Path $configDirectory "providers.toml"
    $guardRejected = $false
    try {
        & $uninstaller -Yes | Out-Null
    }
    catch {
        $guardRejected = $_.Exception.Message -like "*nemo.exe est absent*"
    }
    Assert-True $guardRejected "Le désinstalleur n'a pas refusé de purger le trousseau sans nemo.exe"
    Assert-True (Test-Path -LiteralPath $configDirectory) "Le garde-fou a supprimé la configuration"
    Assert-True (Test-Path -LiteralPath (Join-Path $vaultDirectory "keep.txt")) "Le garde-fou a touché au vault"
    Remove-Item -LiteralPath $providerRegistry -Force

    Set-Content -LiteralPath (Join-Path $installDirectory "nemo.exe") -Value "nemo binary"
    Set-Content -LiteralPath (Join-Path $installDirectory "whisper-cli.exe") -Value "whisper binary"

    $pathEntries = @($oldUserPath -split ';' | Where-Object { $_ })
    if ($pathEntries -notcontains $installDirectory) {
        [Environment]::SetEnvironmentVariable("Path", (@($pathEntries) + $installDirectory) -join ';', "User")
    }

    & $uninstaller -DryRun | Out-Null
    Assert-True (Test-Path -LiteralPath (Join-Path $vaultDirectory "keep.txt")) "-DryRun a touché au vault"
    Assert-True (Test-Path -LiteralPath (Join-Path $dataDirectory "defaults.json")) "-DryRun a supprimé defaults.json"

    & $uninstaller -Yes | Out-Null

    Assert-True (-not (Test-Path -LiteralPath $configDirectory)) "Le dossier de configuration subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $dataDirectory "defaults.json"))) "defaults.json subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $dataDirectory "logs"))) "Les logs subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $dataDirectory "dependency-scripts"))) "Les scripts utilitaires subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $dataDirectory "resources"))) "Les ressources installées subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA "Nemo\Nemo\data"))) "Les ressources locales subsistent"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $dataDirectory "runtime"))) "L'ancien runtime subsiste"
    Assert-True (-not (Test-Path -LiteralPath $cacheDirectory)) "Le cache subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA "Nemo\Nemo"))) "Le dossier parent du cache subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $installDirectory "whisper-cli.exe"))) "whisper-cli subsiste"
    Assert-True (-not (Test-Path -LiteralPath $installDirectory)) "Le dossier d'installation subsiste"
    Assert-True (Test-Path -LiteralPath (Join-Path $vaultDirectory "keep.txt")) "Le vault a été supprimé"

    $remainingPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $stillRegistered = @($remainingPath -split ';' | Where-Object {
        $_ -and [string]::Equals(
            [IO.Path]::GetFullPath($_.Trim().Trim('"')).TrimEnd('\'),
            [IO.Path]::GetFullPath($installDirectory).TrimEnd('\'),
            [StringComparison]::OrdinalIgnoreCase
        )
    })
    Assert-True ($stillRegistered.Count -eq 0) "L'entrée Nemo subsiste dans le PATH utilisateur"

    Write-Output "Désinstallation Windows : tests réussis (vault préservé, résidus gérés supprimés)."
}
finally {
    [Environment]::SetEnvironmentVariable("Path", $oldUserPath, "User")
    $env:APPDATA = $oldAppData
    $env:LOCALAPPDATA = $oldLocalAppData
    if (Test-Path -LiteralPath $tempRoot) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force
    }
}
