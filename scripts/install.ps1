param(
    [string]$Version = "latest"
)

$ErrorActionPreference = "Stop"
$repository = "Dasero197/nemo"
$asset = "nemo-windows-x86_64.zip"

if (-not $env:APPDATA -or -not $env:LOCALAPPDATA -or -not $env:TEMP) {
    throw "APPDATA, LOCALAPPDATA et TEMP doivent être définis pour installer Nemo."
}

if ($Version -ne "latest" -and $Version -notmatch '^v?[A-Za-z0-9][A-Za-z0-9._-]*$') {
    throw "Tag de version invalide : $Version"
}

if ($Version -eq "latest") {
    $releaseUrl = "https://github.com/$repository/releases/latest/download"
} else {
    $releaseUrl = "https://github.com/$repository/releases/download/$Version"
}

$tempDirectory = Join-Path $env:TEMP ("nemo-install-" + [guid]::NewGuid())
$installDirectory = Join-Path $env:LOCALAPPDATA "Programs\Nemo"
New-Item -ItemType Directory -Path $tempDirectory | Out-Null

try {
    $archive = Join-Path $tempDirectory $asset
    $checksums = Join-Path $tempDirectory "SHA256SUMS.txt"
    Invoke-WebRequest -Uri "$releaseUrl/$asset" -OutFile $archive
    Invoke-WebRequest -Uri "$releaseUrl/SHA256SUMS.txt" -OutFile $checksums

    $checksumLine = Get-Content $checksums |
        Where-Object { $_ -match ("^([0-9a-fA-F]{64})\s+" + [regex]::Escape($asset) + "$") } |
        Select-Object -First 1
    if (-not $checksumLine) {
        throw "Aucune somme SHA-256 publiée pour $asset"
    }
    $expectedHash = ($checksumLine -split '\s+')[0].ToLowerInvariant()
    $actualHash = (Get-FileHash -Path $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualHash -ne $expectedHash) {
        throw "La somme SHA-256 de $asset ne correspond pas"
    }

    Expand-Archive -Path $archive -DestinationPath $tempDirectory
    $stagedBinary = Join-Path $tempDirectory "nemo\nemo.exe"
    $stagedDefaults = Join-Path $tempDirectory "nemo\config\defaults.json"
    if (-not (Test-Path -LiteralPath $stagedBinary -PathType Leaf) -or
        -not (Test-Path -LiteralPath $stagedDefaults -PathType Leaf)) {
        throw "Archive invalide : nemo.exe ou config/defaults.json absent"
    }

    New-Item -ItemType Directory -Path $installDirectory -Force | Out-Null
    Copy-Item -LiteralPath $stagedBinary -Destination (Join-Path $installDirectory "nemo.exe") -Force

    # Keep the installed defaults in the same ProjectDirs data directory used by
    # Nemo at runtime (Roaming\Nemo\Nemo\data on Windows).
    $dataDirectory = Join-Path $env:APPDATA "Nemo\Nemo\data"
    New-Item -ItemType Directory -Path $dataDirectory -Force | Out-Null
    Copy-Item -LiteralPath $stagedDefaults -Destination (Join-Path $dataDirectory "defaults.json") -Force

    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $pathEntries = @($userPath -split ';' | Where-Object { $_ })
    if ($pathEntries -notcontains $installDirectory) {
        $newPath = (@($pathEntries) + $installDirectory) -join ';'
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        Write-Output "Ajouté au PATH utilisateur : $installDirectory (ouvre un nouveau terminal)"
    }

    Write-Output "Nemo installé dans $installDirectory"
    & (Join-Path $installDirectory "nemo.exe") --version
} finally {
    Remove-Item -LiteralPath $tempDirectory -Recurse -Force
}
