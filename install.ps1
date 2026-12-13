param(
    [ValidateSet("cli", "gui")]
    [string]$Product = "cli",
    [switch]$NoPathUpdate,
    [switch]$Force
)

$ErrorActionPreference = "Stop"

$version = if ($env:IMG_VERSION) { $env:IMG_VERSION } else { "latest" }
$downloadBase = if ($env:IMG_DOWNLOAD_BASE) { $env:IMG_DOWNLOAD_BASE } else { "https://becomeopc.com/dl/img/latest" }
$downloadBase = $downloadBase.TrimEnd('/')
$releaseApi = if ($env:IMG_RELEASE_API) { $env:IMG_RELEASE_API } else { "https://becomeopc.com/api/v1/releases/public/products/img/latest" }

$forceInstall = $Force.IsPresent
if (-not $forceInstall -and $env:IMG_INSTALL_FORCE) {
    if ($env:IMG_INSTALL_FORCE -match '^(1|true|yes)$') {
        $forceInstall = $true
    } elseif ($env:IMG_INSTALL_FORCE -notmatch '^(0|false|no)$') {
        throw "Invalid IMG_INSTALL_FORCE value: $($env:IMG_INSTALL_FORCE)"
    }
}

$architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
if ($architecture -ne "x64") {
    throw "img currently supports Windows x64. Detected: $architecture"
}

function Normalize-PathValue {
    param([string]$PathValue)
    $full = [System.IO.Path]::GetFullPath($PathValue)
    if ($full.Length -gt 3) {
        return $full.TrimEnd('\', '/')
    }
    return $full
}

function Get-ImgBinaryVersion {
    param([string]$BinaryPath)
    if (-not (Test-Path -LiteralPath $BinaryPath)) {
        return "unknown version"
    }
    try {
        $line = (& $BinaryPath --version 2>$null | Select-Object -First 1)
        if (-not $line) {
            $line = (& $BinaryPath version 2>$null | Select-Object -First 1)
        }
        if ($line) {
            return $line.ToString().Trim()
        }
    } catch {}
    return "unknown version"
}

function Assert-FileSha256 {
    param(
        [string]$FilePath,
        [string]$ChecksumPath,
        [string]$AssetName
    )
    $pattern = "^\s*([0-9a-fA-F]{64})\s+\*?$([regex]::Escape($AssetName))\s*$"
    $expected = $null
    foreach ($line in (Get-Content -LiteralPath $ChecksumPath)) {
        if ($line.Trim() -match $pattern) {
            $expected = $Matches[1].ToLowerInvariant()
            break
        }
    }
    if (-not $expected) {
        Remove-Item -LiteralPath $FilePath, $ChecksumPath -Force -ErrorAction SilentlyContinue
        throw "Valid SHA-256 checksum for $AssetName was not found."
    }
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $FilePath).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        Remove-Item -LiteralPath $FilePath, $ChecksumPath -Force -ErrorAction SilentlyContinue
        throw "Checksum verification failed for $AssetName (expected $expected, got $actual); temporary files removed."
    }
    if ($env:IMG_EXPECTED_SHA256) {
        $pinned = ($env:IMG_EXPECTED_SHA256 -replace '\s+', '').ToLowerInvariant()
        if ($pinned -notmatch '^[0-9a-f]{64}$') {
            Remove-Item -LiteralPath $FilePath, $ChecksumPath -Force -ErrorAction SilentlyContinue
            throw "IMG_EXPECTED_SHA256 must be a 64-character hexadecimal SHA-256 digest."
        }
        if ($actual -ne $pinned) {
            Remove-Item -LiteralPath $FilePath, $ChecksumPath -Force -ErrorAction SilentlyContinue
            throw "Checksum verification failed against IMG_EXPECTED_SHA256 for $AssetName (expected $pinned, got $actual); temporary files removed."
        }
    }
}

$defaultInstallDir = Join-Path $env:LOCALAPPDATA "Programs\img"
$installDir = if ($env:IMG_INSTALL_DIR) { $env:IMG_INSTALL_DIR } else { $defaultInstallDir }
$installDirNorm = Normalize-PathValue $installDir
$targetExe = Join-Path $installDirNorm "img.exe"
$targetDisplay = if ($Product -eq "gui") { "Windows GUI installer" } else { $targetExe }

$seenPaths = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
$conflicts = New-Object 'System.Collections.Generic.List[string]'
$hints = New-Object 'System.Collections.Generic.List[string]'

function Add-Conflict {
    param([string]$Channel, [string]$PathValue, [string]$VersionText, [string]$Hint)
    $conflicts.Add("  - ${Channel}: ${PathValue} (${VersionText})")
    if ($Hint -and -not $hints.Contains($Hint)) {
        $hints.Add($Hint)
    }
}

# Detect npm global installations.
$npmCmd = if ($env:IMG_NPM_CMD) { $env:IMG_NPM_CMD } else {
    $cmd = Get-Command npm -ErrorAction SilentlyContinue
    if ($cmd) { $cmd.Source } else { $null }
}
if ($npmCmd -and (Test-Path -LiteralPath $npmCmd)) {
    try {
        $npmPrefixRaw = (& $npmCmd prefix -g 2>$null | Select-Object -First 1)
    } catch {
        $npmPrefixRaw = $null
    }
    if ($npmPrefixRaw) {
        $npmPrefixNorm = Normalize-PathValue $npmPrefixRaw.ToString().Trim()
        $npmBin = Join-Path $npmPrefixNorm "img.cmd"
        $npmPkg = Join-Path $npmPrefixNorm "node_modules\@becomeopc\img"
        $npmPkgPlain = Join-Path $npmPrefixNorm "node_modules\img"
        $npmDetected = $false
        if (Test-Path -LiteralPath $npmPkg) {
            $npmDetected = $true
        } elseif (Test-Path -LiteralPath $npmBin) {
            if ((Test-Path -LiteralPath $npmPkgPlain) -or ((Get-Content -LiteralPath $npmBin -Raw -ErrorAction SilentlyContinue) -match 'node_modules')) {
                $npmDetected = $true
            }
        }
        if ($npmDetected) {
            $reportPath = if (Test-Path -LiteralPath $npmBin) { $npmBin } else { $npmPkg }
            $ver = if (Test-Path -LiteralPath $npmBin) { Get-ImgBinaryVersion $npmBin } else { "unknown version" }
            if ($seenPaths.Add((Normalize-PathValue $reportPath))) {
                Add-Conflict "npm global" $reportPath $ver "npm update -g @becomeopc/img (or npm uninstall -g @becomeopc/img)"
            }
        }
    }
}

# Detect existing default installation when installing to a different directory.
$defaultExe = Join-Path (Normalize-PathValue $defaultInstallDir) "img.exe"
if ((Test-Path -LiteralPath $defaultExe) -and ($defaultExe -ne $targetExe)) {
    if ($seenPaths.Add((Normalize-PathValue $defaultExe))) {
        Add-Conflict "existing default install" $defaultExe (Get-ImgBinaryVersion $defaultExe) "remove $defaultExe or install to $defaultInstallDir"
    }
}

# Detect other img executables on PATH.
foreach ($found in (Get-Command img -All -CommandType Application -ErrorAction SilentlyContinue)) {
    if (-not $found.Source) { continue }
    $foundNorm = Normalize-PathValue $found.Source
    if ($foundNorm.Equals($targetExe, [System.StringComparison]::OrdinalIgnoreCase)) { continue }
    if ($seenPaths.Contains($foundNorm)) { continue }
    $null = $seenPaths.Add($foundNorm)
    $channel = "other PATH install"
    $hint = "remove $foundNorm or adjust PATH"
    if ($foundNorm -match '\\scoop\\') {
        $channel = "Scoop"
        $hint = "scoop update img (or scoop uninstall img)"
    } elseif ($foundNorm -match '\\chocolatey\\') {
        $channel = "Chocolatey"
        $hint = "choco upgrade img (or choco uninstall img)"
    }
    Add-Conflict $channel $foundNorm (Get-ImgBinaryVersion $foundNorm) $hint
}

if ($Product -eq "cli" -and (Test-Path -LiteralPath $targetExe) -and -not $seenPaths.Contains($targetExe)) {
    Write-Host "Existing img installation found at $targetExe ($(Get-ImgBinaryVersion $targetExe)); upgrading in place."
}

if ($conflicts.Count -gt 0) {
    Write-Warning ("Detected existing img installation(s) from another channel:`n" + ($conflicts -join "`n"))
    Write-Warning "Installing to $targetDisplay may cause PATH shadowing between channels."
    if ($hints.Count -gt 0) {
        Write-Warning ("Recommended: " + ($hints -join "; ") + ".")
    }
    if ($forceInstall) {
        Write-Warning "Continuing because IMG_INSTALL_FORCE=1 / -Force is set."
    } elseif ([Environment]::UserInteractive -and -not [Console]::IsInputRedirected -and -not [Console]::IsOutputRedirected -and -not $env:CI -and $env:IMG_NONINTERACTIVE -ne '1') {
        $reply = Read-Host "Proceed anyway and install to $targetDisplay? [y/N]"
        if ($reply -notmatch '^(y|yes)$') {
            throw "Installation aborted to avoid PATH shadowing (re-run with IMG_INSTALL_FORCE=1 or -Force to override)."
        }
    } else {
        throw "Refusing to install in non-interactive mode to avoid PATH shadowing. Re-run with IMG_INSTALL_FORCE=1 (or -Force) to install anyway."
    }
}

if ($Product -eq "gui") {
    $version = $version -replace '^(desktop-v|v)',''
    if ($env:IMG_LOCAL_PACKAGE_DIR) {
        if ($version -eq "latest") { throw "Set IMG_VERSION when installing a local GUI package" }
    } elseif ($version -eq "latest") {
        $release = Invoke-RestMethod -Uri $releaseApi
        $version = $release.release.version
    } else {
        throw "Version pinning is not supported; the platform serves the latest release."
    }
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "Invalid desktop version" }
    $asset = "img-desktop_${version}_windows_x86_64.exe"
    $baseUrl = $downloadBase
    $tempDir = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $tempDir | Out-Null
    try {
        $package = Join-Path $tempDir $asset
        $checksum = "$package.sha256"
        if ($env:IMG_LOCAL_PACKAGE_DIR) {
            Copy-Item (Join-Path $env:IMG_LOCAL_PACKAGE_DIR $asset) $package
            Copy-Item (Join-Path $env:IMG_LOCAL_PACKAGE_DIR "$asset.sha256") $checksum
        } else {
            Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset" -OutFile $package
            Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset.sha256" -OutFile $checksum
        }
        Assert-FileSha256 -FilePath $package -ChecksumPath $checksum -AssetName $asset
        $process = Start-Process -FilePath $package -ArgumentList '/CLOSEAPPLICATIONS','/NORESTART' -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "Desktop installer failed: $($process.ExitCode)" }
    } finally {
        if (Test-Path -LiteralPath $tempDir) { Remove-Item -LiteralPath $tempDir -Recurse -Force }
    }
    return
}

$asset = "img_windows_amd64.zip"
if (-not $env:IMG_LOCAL_PACKAGE_DIR -and $version -ne "latest") {
    throw "Version pinning is not supported; the platform serves the latest release."
}
$baseUrl = $downloadBase

$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("img-install-" + [guid]::NewGuid().ToString("N"))
$archive = Join-Path $tempDir $asset
$checksums = Join-Path $tempDir "checksums.txt"
$expanded = Join-Path $tempDir "expanded"

try {
    New-Item -ItemType Directory -Path $tempDir | Out-Null
    Write-Host "Downloading img..."
    if ($env:IMG_LOCAL_PACKAGE_DIR) {
        Copy-Item (Join-Path $env:IMG_LOCAL_PACKAGE_DIR $asset) $archive
        Copy-Item (Join-Path $env:IMG_LOCAL_PACKAGE_DIR "checksums.txt") $checksums
    } else {
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset" -OutFile $archive
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/checksums.txt" -OutFile $checksums
    }

    Assert-FileSha256 -FilePath $archive -ChecksumPath $checksums -AssetName $asset

    Expand-Archive -Path $archive -DestinationPath $expanded -Force
    $source = Join-Path $expanded "img.exe"
    if (-not (Test-Path -LiteralPath $source)) {
        throw "The release package does not contain img.exe."
    }

    New-Item -ItemType Directory -Force -Path $installDirNorm | Out-Null
    Copy-Item -Force $source $targetExe

    if (-not $NoPathUpdate) {
        $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
        $pathEntries = if ($userPath) { $userPath -split ";" } else { @() }
        if ($pathEntries -notcontains $installDirNorm) {
            $newUserPath = if ($userPath) { "$userPath;$installDirNorm" } else { $installDirNorm }
            [Environment]::SetEnvironmentVariable("Path", $newUserPath, "User")
        }
    }
    if (($env:Path -split ";") -notcontains $installDirNorm) {
        $env:Path = "$installDirNorm;$env:Path"
    }

    Write-Host "img installed successfully."
    & $targetExe version
} finally {
    if (Test-Path -LiteralPath $tempDir) {
        Remove-Item -LiteralPath $tempDir -Recurse -Force
    }
}
