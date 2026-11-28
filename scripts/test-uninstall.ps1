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
    Set-Content -LiteralPath (Join-Path $configDirectory "providers.toml") -Value "providers = []"
    Set-Content -LiteralPath (Join-Path $configDirectory "defaults.toml") -Value "timezone = 'UTC'"
    Set-Content -LiteralPath (Join-Path $dataDirectory "defaults.json") -Value "{}"
    Set-Content -LiteralPath (Join-Path $dataDirectory "logs\nemo-test.log") -Value "log"
    Set-Content -LiteralPath (Join-Path $vaultDirectory "keep.txt") -Value "vault data must survive"
    Set-Content -LiteralPath (Join-Path $cacheDirectory "cache.bin") -Value "cache"

    # Compile a tiny native stub so the test exercises the keyring cleanup gate
    # without invoking the real Nemo binary or touching the runner's keyring.
    $markerPath = Join-Path $tempRoot "keyring-cleanup-called.txt"
    $env:NEMO_UNINSTALL_STUB_MARKER = $markerPath
    $stubSource = @"
using System;
using System.IO;
public static class NemoUninstallStub {
    public static int Main(string[] args) {
        bool expected = args.Length == 3 && args[0] == "config" &&
            args[1] == "providers" && args[2] == "remove-all-credentials";
        if (!expected) return 2;
        File.WriteAllText(Environment.GetEnvironmentVariable("NEMO_UNINSTALL_STUB_MARKER"), "called");
        return 0;
    }
}
"@
    Add-Type -TypeDefinition $stubSource -OutputAssembly (Join-Path $installDirectory "nemo.exe") -OutputType ConsoleApplication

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
    Assert-True (-not (Test-Path -LiteralPath $cacheDirectory)) "Le cache subsiste"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA "Nemo\Nemo"))) "Le dossier parent du cache subsiste"
    Assert-True (-not (Test-Path -LiteralPath $installDirectory)) "Le dossier d'installation subsiste"
    Assert-True (Test-Path -LiteralPath $markerPath) "Le nettoyage du trousseau n'a pas été exécuté"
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
    Remove-Item Env:NEMO_UNINSTALL_STUB_MARKER -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $tempRoot) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force
    }
}
