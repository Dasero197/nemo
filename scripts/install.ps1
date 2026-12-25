param(
    [string]$Version = "latest"
)

$ErrorActionPreference = "Stop"
$repository = "Dasero197/nemo"
$asset = "nemo-windows-x86_64.zip"

function Invoke-DownloadWithProgress {
    param(
        [Parameter(Mandatory)][string]$Uri,
        [Parameter(Mandatory)][string]$Destination,
        [Parameter(Mandatory)][string]$Activity
    )

    Add-Type -AssemblyName System.Net.Http
    $client = New-Object System.Net.Http.HttpClient
    $client.Timeout = [TimeSpan]::FromMinutes(10)
    $response = $null
    $downloadStream = $null
    $outputStream = $null
    $downloadFailed = $false

    try {
        $response = $client.GetAsync(
            $Uri,
            [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead
        ).GetAwaiter().GetResult()
        $response.EnsureSuccessStatusCode()
        $totalBytes = $response.Content.Headers.ContentLength
        $downloadStream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        $outputStream = [System.IO.File]::Open(
            $Destination,
            [System.IO.FileMode]::CreateNew,
            [System.IO.FileAccess]::Write,
            [System.IO.FileShare]::None
        )
        $buffer = New-Object byte[] 65536
        [long]$downloadedBytes = 0

        while (($bytesRead = $downloadStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
            $outputStream.Write($buffer, 0, $bytesRead)
            $downloadedBytes += $bytesRead
            if ($totalBytes -gt 0) {
                $percent = [int][Math]::Min(100, ($downloadedBytes * 100 / $totalBytes))
                $status = "{0:N1} / {1:N1} MiB" -f `
                    ($downloadedBytes / 1MB), ($totalBytes / 1MB)
                Write-Progress -Activity $Activity -Status $status -PercentComplete $percent
            } else {
                Write-Progress -Activity $Activity -Status "$downloadedBytes octets téléchargés"
            }
        }
    } catch {
        $downloadFailed = $true
        throw
    } finally {
        if ($outputStream) { $outputStream.Dispose() }
        if ($downloadStream) { $downloadStream.Dispose() }
        if ($response) { $response.Dispose() }
        if ($client) { $client.Dispose() }
        if ($downloadFailed) {
            Remove-Item -LiteralPath $Destination -Force -ErrorAction SilentlyContinue
        }
        Write-Progress -Activity $Activity -Completed
    }
}

if (-not $env:APPDATA -or -not $env:LOCALAPPDATA -or -not $env:TEMP) {
    throw "APPDATA, LOCALAPPDATA et TEMP doivent être définis pour installer Nemo."
}

if ($Version -eq "latest") {
    $latestRelease = Invoke-RestMethod `
        -Uri "https://api.github.com/repos/$repository/releases/latest" `
        -Headers @{ "User-Agent" = "nemo-installer" } `
        -TimeoutSec 15
    $Version = [string]$latestRelease.tag_name
}

if ($Version -notmatch '^v?[A-Za-z0-9][A-Za-z0-9._-]*$') {
    throw "Tag de version invalide : $Version"
}

$targetVersion = $Version.TrimStart('v')
$installDirectory = Join-Path $env:LOCALAPPDATA "Programs\Nemo"
$installedBinary = Join-Path $installDirectory "nemo.exe"
if (Test-Path -LiteralPath $installedBinary -PathType Leaf) {
    $installedOutput = & $installedBinary --version 2>$null
    $installedExitCode = $LASTEXITCODE
    if ($installedExitCode -eq 0 -and $installedOutput) {
        $installedVersion = (($installedOutput -join " ").Trim() -split '\s+')[-1].TrimStart('v')
        if ($installedVersion -eq $targetVersion) {
            Write-Output "Nemo $targetVersion est déjà installé ; aucun téléchargement nécessaire."
            return
        }
    }
}

$releaseUrl = "https://github.com/$repository/releases/download/$Version"
$tempDirectory = Join-Path $env:TEMP ("nemo-install-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $tempDirectory | Out-Null

try {
    $archive = Join-Path $tempDirectory $asset
    $checksums = Join-Path $tempDirectory "SHA256SUMS.txt"
    Invoke-DownloadWithProgress "$releaseUrl/$asset" $archive "Téléchargement de Nemo"
    Invoke-DownloadWithProgress "$releaseUrl/SHA256SUMS.txt" $checksums "Téléchargement des sommes de contrôle"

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
    # Licences des polices intégrées au binaire (Inter, DejaVu), à côté de defaults.json.
    $stagedLicenses = Join-Path $tempDirectory "nemo\licenses\fonts"
    if (Test-Path -LiteralPath $stagedLicenses -PathType Container) {
        $licensesDirectory = Join-Path $dataDirectory "font-licenses"
        New-Item -ItemType Directory -Path $licensesDirectory -Force | Out-Null
        Get-ChildItem -LiteralPath $stagedLicenses -File | ForEach-Object {
            Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $licensesDirectory $_.Name) -Force
        }
    }
    # Les versions antérieures copiaient des scripts d'installation de dépendances ;
    # Nemo installe désormais ses dépendances lui-même (`nemo deps tools install`).
    $legacyScripts = Join-Path $dataDirectory "dependency-scripts"
    if (Test-Path -LiteralPath $legacyScripts -PathType Container) {
        $legacyItem = Get-Item -LiteralPath $legacyScripts -Force
        # Une jonction ou un lien est retiré seul, sans jamais suivre sa cible.
        if ($legacyItem.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            $legacyItem.Delete()
        } else {
            Remove-Item -LiteralPath $legacyScripts -Recurse -Force
        }
    }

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
