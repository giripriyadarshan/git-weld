<#
.SYNOPSIS
  Install git-weld on Windows from GitHub Releases with SHA-256 verification.

.PARAMETER Version
  Release version or tag to install (for example: 0.1.0 or v0.1.0). Defaults to
  the GIT_WELD_VERSION environment variable or the latest stable release.

.PARAMETER InstallDir
  Destination directory for git-weld.exe. Defaults to the GIT_WELD_INSTALL_DIR
  environment variable or %LOCALAPPDATA%\Programs\git-weld\bin.

.PARAMETER Target
  Optional target triple override (x86_64-pc-windows-msvc or aarch64-pc-windows-msvc).

.PARAMETER Repo
  GitHub repository in owner/name format. Defaults to giripriyadarshan/git-weld.

.PARAMETER VerifyAttestation
  Verify SLSA build provenance using the GitHub CLI (`gh attestation verify`)
  after SHA-256 verification. Can also be enabled via GIT_WELD_VERIFY_ATTESTATION.
#>
[CmdletBinding()]
param(
  [string]$Version = $env:GIT_WELD_VERSION,
  [string]$InstallDir = $env:GIT_WELD_INSTALL_DIR,
  [string]$Target = $env:GIT_WELD_TARGET,
  [string]$Repo = $(if ($env:GIT_WELD_REPO) { $env:GIT_WELD_REPO } else { "giripriyadarshan/git-weld" }),
  [switch]$VerifyAttestation
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Test-SafeToken {
  param(
    [Parameter(Mandatory = $true)][string]$Name,
    [Parameter(Mandatory = $true)][string]$Value
  )
  if ([string]::IsNullOrWhiteSpace($Value) -or $Value -notmatch '^[A-Za-z0-9._+-]+$' -or $Value -like '*..*') {
    throw "Invalid $Name value: $Value"
  }
}

function ConvertTo-BoolFlag {
  param(
    [Parameter(Mandatory = $true)][string]$Name,
    [AllowNull()][string]$Value
  )
  if ([string]::IsNullOrWhiteSpace($Value)) {
    return $false
  }
  switch ($Value.Trim().ToLowerInvariant()) {
    "0" { return $false }
    "false" { return $false }
    "no" { return $false }
    "off" { return $false }
    "1" { return $true }
    "true" { return $true }
    "yes" { return $true }
    "on" { return $true }
    default { throw "Invalid boolean value for ${Name}: $Value" }
  }
}

function Get-WindowsTarget {
  $arch = $null
  try {
    $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
  } catch {
    $arch = $null
  }

  if (-not $arch) {
    if ($env:PROCESSOR_ARCHITEW6432) {
      $arch = $env:PROCESSOR_ARCHITEW6432
    } else {
      $arch = $env:PROCESSOR_ARCHITECTURE
    }
  }

  switch -Regex ($arch) {
    '^(X64|AMD64)$' { return "x86_64-pc-windows-msvc" }
    '^(Arm64|ARM64)$' { return "aarch64-pc-windows-msvc" }
    default { throw "Unsupported Windows architecture: $arch" }
  }
}

function Resolve-LatestTag {
  param([Parameter(Mandatory = $true)][string]$Repository)
  $apiUrl = "https://api.github.com/repos/$Repository/releases/latest"
  $headers = @{ "User-Agent" = "git-weld-installer" }
  $release = Invoke-RestMethod -Uri $apiUrl -Headers $headers
  if (-not $release -or -not $release.tag_name) {
    throw "Failed to resolve latest release tag from $apiUrl"
  }
  return [string]$release.tag_name
}

function Get-ExpectedSha256 {
  param(
    [Parameter(Mandatory = $true)][string]$SumsPath,
    [Parameter(Mandatory = $true)][string]$ArchiveName
  )
  $matchesFound = @()
  foreach ($line in Get-Content -LiteralPath $SumsPath) {
    $trimmed = $line.Trim()
    if (-not $trimmed) {
      continue
    }
    if ($trimmed -match '^([0-9A-Fa-f]{64})\s+\*?(?:\./)?(.+)$') {
      $digest = $Matches[1].ToLowerInvariant()
      $fileName = $Matches[2].Trim()
      if ($fileName -eq $ArchiveName) {
        $matchesFound += $digest
      }
    }
  }
  if ($matchesFound.Count -ne 1) {
    throw "Missing or ambiguous SHA256SUMS entry for $ArchiveName (found $($matchesFound.Count))"
  }
  return $matchesFound[0]
}

if ($Repo -notmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' -or $Repo -like '*..*') {
  throw "Invalid repository (expected owner/name): $Repo"
}

$shouldVerifyAttestation = $VerifyAttestation.IsPresent -or (ConvertTo-BoolFlag -Name "GIT_WELD_VERIFY_ATTESTATION" -Value $env:GIT_WELD_VERIFY_ATTESTATION)

if (-not $InstallDir) {
  if ($env:LOCALAPPDATA) {
    $InstallDir = Join-Path $env:LOCALAPPDATA "Programs\git-weld\bin"
  } elseif ($HOME) {
    $InstallDir = Join-Path $HOME ".local\bin"
  } else {
    throw "Unable to determine a default install directory; pass -InstallDir."
  }
}

if ($PSVersionTable.PSVersion.Major -lt 6) {
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
}

if (-not $Target) {
  $Target = Get-WindowsTarget
} else {
  Test-SafeToken -Name "Target" -Value $Target
  if ($Target -ne "x86_64-pc-windows-msvc" -and $Target -ne "aarch64-pc-windows-msvc") {
    throw "Unsupported Windows target: $Target"
  }
}

if (-not $Version -or $Version -eq "latest") {
  $Tag = Resolve-LatestTag -Repository $Repo
} elseif ($Version.StartsWith("v")) {
  $Tag = $Version
} else {
  $Tag = "v$Version"
}

Test-SafeToken -Name "release tag" -Value $Tag
if ($Tag -notmatch '^v[0-9]') {
  throw "Release tag must start with v<digit>: $Tag"
}

$pkgDir = "git-weld-$Target-$Tag"
$archiveName = "$pkgDir.zip"
$baseUrl = "https://github.com/$Repo/releases/download/$Tag"

$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("git-weld-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $tempDir -Force | Out-Null

try {
  $archivePath = Join-Path $tempDir $archiveName
  $sumsPath = Join-Path $tempDir "SHA256SUMS"
  $extractDir = Join-Path $tempDir "extract"

  Write-Host "Downloading $archiveName..."
  Invoke-WebRequest -Uri "$baseUrl/$archiveName" -OutFile $archivePath -UseBasicParsing
  Invoke-WebRequest -Uri "$baseUrl/SHA256SUMS" -OutFile $sumsPath -UseBasicParsing

  $expectedSha = Get-ExpectedSha256 -SumsPath $sumsPath -ArchiveName $archiveName
  $actualSha = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actualSha -ne $expectedSha) {
    throw "SHA-256 verification failed for $archiveName (expected $expectedSha, got $actualSha)"
  }

  if ($shouldVerifyAttestation) {
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
      throw "Required command not found for attestation verification: gh"
    }
    Write-Host "Verifying SLSA build provenance for $archiveName..."
    & gh attestation verify $archivePath --repo $Repo
    if ($LASTEXITCODE -ne 0) {
      throw "SLSA build provenance verification failed for $archiveName"
    }
  }

  Expand-Archive -LiteralPath $archivePath -DestinationPath $extractDir -Force

  $sourceBin = Join-Path (Join-Path $extractDir $pkgDir) "git-weld.exe"
  if (-not (Test-Path -LiteralPath $sourceBin -PathType Leaf)) {
    throw "Expected binary not found inside archive: $pkgDir\git-weld.exe"
  }

  New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
  $destBin = Join-Path $InstallDir "git-weld.exe"
  $stagedBin = Join-Path $InstallDir (".git-weld.tmp." + [System.Guid]::NewGuid().ToString("N") + ".exe")
  Copy-Item -LiteralPath $sourceBin -Destination $stagedBin -Force
  Move-Item -LiteralPath $stagedBin -Destination $destBin -Force

  Write-Host "Installed git-weld $Tag to $destBin"

  $normalizedInstall = [System.IO.Path]::GetFullPath($InstallDir).TrimEnd('\')
  $onPath = $false
  foreach ($entry in ($env:Path -split ';')) {
    if (-not $entry) {
      continue
    }
    try {
      if ([System.IO.Path]::GetFullPath($entry).TrimEnd('\') -ieq $normalizedInstall) {
        $onPath = $true
        break
      }
    } catch {
      continue
    }
  }
  if (-not $onPath) {
    Write-Host "Note: $InstallDir is not on PATH. Add it to your user PATH to run git-weld directly."
  }
} finally {
  if (Test-Path -LiteralPath $tempDir) {
    Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue
  }
}
