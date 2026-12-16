# Install bob (CLI + bob-exec + bob-desktop) on Windows x86_64.
# Usage:
#   irm https://raw.githubusercontent.com/mircodz/bob/main/install.ps1 | iex
#
# Optional environment variables:
#   BOB_INSTALL_DIR  Destination directory (default: $env:LOCALAPPDATA\bob\bin)
#   BOB_VERSION      Release tag to install, e.g. v0.1.140 (default: latest)
#   BOB_NO_DESKTOP   Set to 1 to skip installing bob-desktop.exe

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = "mircodz/bob"
$InstallDir = if ($env:BOB_INSTALL_DIR) { $env:BOB_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "bob\bin" }
$Version = if ($env:BOB_VERSION) { $env:BOB_VERSION } else { "latest" }
$NoDesktop = ($env:BOB_NO_DESKTOP -eq "1")

$Arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($Arch -ne "AMD64") {
    throw "No prebuilt bob binary for Windows $Arch. Build from source with: cargo install --locked --git https://github.com/$Repo bob"
}
$Target = "x86_64-pc-windows-msvc"

if ($Version -eq "latest") {
    $BaseUrl = "https://github.com/$Repo/releases/latest/download"
} else {
    $Tag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
    $BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
}

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("bob-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TmpDir -Force | Out-Null

try {
    Write-Host "Installing bob ($Version) for $Target into $InstallDir..."

    $SumsPath = Join-Path $TmpDir "SHA256SUMS"
    Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS" -OutFile $SumsPath -UseBasicParsing

    $Checksums = @{}
    foreach ($line in Get-Content $SumsPath) {
        if ($line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
            $Checksums[$Matches[2]] = $Matches[1].ToLowerInvariant()
        }
    }

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null

    $Binaries = @(
        @{ Name = "bob-exec"; Required = $true }
    )
    if (-not $NoDesktop) {
        $Binaries += @{ Name = "bob-desktop"; Required = $false }
    }
    $Binaries += @{ Name = "bob"; Required = $true }

    foreach ($bin in $Binaries) {
        $asset = "$($bin.Name)-$Target.exe"
        if (-not $Checksums.ContainsKey($asset)) {
            if ($bin.Required) {
                throw "SHA256SUMS does not list $asset"
            }
            continue
        }

        $staged = Join-Path $TmpDir "$($bin.Name).exe"
        Write-Host "  downloading $asset..."
        Invoke-WebRequest -Uri "$BaseUrl/$asset" -OutFile $staged -UseBasicParsing

        $actual = (Get-FileHash -Path $staged -Algorithm SHA256).Hash.ToLowerInvariant()
        $expected = $Checksums[$asset]
        if ($actual -ne $expected) {
            throw "Checksum mismatch for $asset (expected $expected, got $actual)"
        }

        $dest = Join-Path $InstallDir "$($bin.Name).exe"
        Move-Item -Path $staged -Destination $dest -Force
    }

    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $PathEntries = if ($UserPath) { $UserPath -split ";" | Where-Object { $_ -ne "" } } else { @() }
    $NormalizedInstall = $InstallDir.TrimEnd("\").ToLowerInvariant()
    $InUserPath = $PathEntries | Where-Object { $_.TrimEnd("\").ToLowerInvariant() -eq $NormalizedInstall }
    if (-not $InUserPath) {
        $NewUserPath = if ($UserPath) { "$InstallDir;$UserPath" } else { $InstallDir }
        [Environment]::SetEnvironmentVariable("Path", $NewUserPath, "User")
        Write-Host "Added $InstallDir to your user PATH."
    }

    $SessionEntries = $env:Path -split ";" | Where-Object { $_ -ne "" }
    $InSessionPath = $SessionEntries | Where-Object { $_.TrimEnd("\").ToLowerInvariant() -eq $NormalizedInstall }
    if (-not $InSessionPath) {
        $env:Path = "$InstallDir;$env:Path"
    }

    $BobExe = Join-Path $InstallDir "bob.exe"
    $InstalledVersion = try { & $BobExe --version } catch { "bob" }
    Write-Host ""
    Write-Host "Installed $InstalledVersion in $InstallDir."
    Write-Host ""
    Write-Host "Get started:"
    Write-Host "  bob login copilot"
    Write-Host "  bob          # start the CLI"
    if (Test-Path (Join-Path $InstallDir "bob-desktop.exe")) {
        Write-Host "  bob desktop  # launch the desktop app"
    }
} finally {
    Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
}
