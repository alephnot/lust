<#
.SYNOPSIS
  Install prebuilt lust binaries from GitHub Releases on Windows (x64).

.DESCRIPTION
  Downloads lust-<tag>-x86_64-pc-windows-msvc.zip and its matching .sha256
  checksum from GitHub Releases, verifies the SHA-256 hash, extracts lust.exe
  into $env:LUST_INSTALL_DIR (default: "$env:LOCALAPPDATA\lust\bin"), and prints
  PATH guidance if needed.
#>
$ErrorActionPreference = "Stop"

$Repo = if ($env:LUST_REPO) { $env:LUST_REPO } else { "alephnot/lust" }
$InstallDir = if ($env:LUST_INSTALL_DIR) { $env:LUST_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "lust\bin" }
$Version = if ($env:LUST_VERSION) { $env:LUST_VERSION } else { "latest" }
$Target = "x86_64-pc-windows-msvc"

if (-not [Environment]::Is64BitOperatingSystem) {
  throw "Unsupported Windows architecture. Build from source with: cargo install --git https://github.com/$Repo"
}

if ($Version -eq "latest") {
  $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ "User-Agent" = "lust-installer" }
  $Tag = $Release.tag_name
} else {
  $Tag = $Version
}

if (-not $Tag) {
  throw "Could not resolve release tag for $Repo."
}

$Pkg = "lust-$Tag-$Target"
$ArchiveName = "$Pkg.zip"
$Url = "https://github.com/$Repo/releases/download/$Tag/$ArchiveName"
$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("lust-install-" + [Guid]::NewGuid().ToString("N"))

try {
  New-Item -ItemType Directory -Path $TempDir | Out-Null
  $ZipPath = Join-Path $TempDir $ArchiveName
  $SumPath = Join-Path $TempDir "$ArchiveName.sha256"

  Write-Host "Downloading $Url..."
  Invoke-WebRequest -Uri $Url -OutFile $ZipPath
  Invoke-WebRequest -Uri "$Url.sha256" -OutFile $SumPath

  $SumLine = (Get-Content -Path $SumPath -TotalCount 1).Trim()
  $Expected = ($SumLine -split "\s+")[0].ToLowerInvariant()
  if ($Expected.Length -ne 64) {
    throw "Malformed checksum file: $SumLine"
  }
  $Actual = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($Actual -ne $Expected) {
    throw "SHA-256 verification failed for $ArchiveName (expected $Expected, got $Actual)."
  }
  Write-Host "$ArchiveName: OK"

  Expand-Archive -Path $ZipPath -DestinationPath $TempDir -Force
  New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
  $SourceExe = Join-Path (Join-Path $TempDir $Pkg) "lust.exe"
  if (-not (Test-Path $SourceExe)) {
    throw "Archive did not contain expected binary: $SourceExe"
  }
  $DestExe = Join-Path $InstallDir "lust.exe"
  Copy-Item -Path $SourceExe -Destination $DestExe -Force
  Write-Host "Installed lust $Tag to $DestExe"

  $PathEntries = ($env:Path -split ";") | ForEach-Object { $_.TrimEnd("\") }
  if ($PathEntries -notcontains $InstallDir.TrimEnd("\")) {
    Write-Host "Add '$InstallDir' to your user PATH to run 'lust' from any shell."
  }
} finally {
  if (Test-Path $TempDir) {
    Remove-Item -Path $TempDir -Recurse -Force
  }
}
