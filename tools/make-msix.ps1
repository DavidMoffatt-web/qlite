# Packs qlite.exe and pdfium.dll into an .msix for the Microsoft Store (or for testing).
#
#   .\tools\make-msix.ps1 -Exe <qlite.exe> -Pdfium <pdfium.dll> [-Out <file.msix>]
#       [-IdentityName <name>] [-Publisher <"CN=...">] [-PublisherDisplayName <name>]
#       [-Version <a.b.c.0>] [-MakeAppx <makeappx.exe>] [-LooseDir <folder>]
#
# The identity defaults are qlite's own, from Partner Center (the app's Product identity page),
# so the .msix is the one to upload. The Store signs the package when it is published, so the
# .msix itself is left unsigned.
#
# Windows installs a full-trust app only from a signed package, so to try a build before the
# Store has signed it, turn on Developer Mode (Settings > System > For developers) and register
# the files in place (uninstall the Store's qlite first; both have the same identity):
#   .\tools\make-msix.ps1 -Exe ... -Pdfium ... -LooseDir C:\qlite-loose
#   Add-AppxPackage -Register C:\qlite-loose\AppxManifest.xml
# and remove it with
#   Get-AppxPackage DavidMoffatt.qlite | Remove-AppxPackage
#
# MakeAppx.exe and MakePri.exe come from the Windows SDK. If it isn't installed, the SDK's build tools
# package is fetched from nuget.org (pinned version and SHA-256) into %LOCALAPPDATA%\qlite-build.
param(
  [string]$Exe = "target\x86_64-pc-windows-gnu\release\qlite.exe",
  [Parameter(Mandatory = $true)][string]$Pdfium,
  [string]$Out = "",
  [string]$IdentityName = "DavidMoffatt.qlite",
  [string]$Publisher = "CN=E13C8921-18E9-4DCB-9580-0F17DF076CE1",
  [string]$PublisherDisplayName = "David Moffatt",
  [string]$Version = "",
  [string]$MakeAppx = "",
  # Lay the package's files out in this empty folder (for `Add-AppxPackage -Register`) instead
  # of packing an .msix.
  [string]$LooseDir = ""
)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot

# The Store wants the last part of the version to be 0.
if (-not $Version) {
  $cargo = Get-Content (Join-Path $Root "Cargo.toml") | Where-Object { $_ -match '^version = "(\d+)\.(\d+)\.(\d+)"' } | Select-Object -First 1
  if (-not $cargo) { throw "no version in Cargo.toml" }
  $null = $cargo -match '^version = "(\d+)\.(\d+)\.(\d+)"'
  $Version = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"
}
if ($Version -notmatch '^\d+\.\d+\.\d+\.0$') { throw "Version must look like 1.2.3.0, not $Version" }
if (-not $Out) { $Out = "qlite-$($Version -replace '\.0$','')-x64.msix" }

function Find-MakeAppx {
  if ($MakeAppx) { return $MakeAppx }
  # Both tools sit in the same folder; MakePri is looked up next to MakeAppx.
  $kits = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
  $found = Get-ChildItem -Path $kits -Filter makeappx.exe -Recurse -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName -Descending | Select-Object -First 1
  if ($found) { return $found.FullName }
  $ver = "10.0.26100.6584"
  $sha = "0fe1f6a5e83781e72a6506c94aed73f17897e0ac4421aedd13560baddd228586"
  $cache = Join-Path $env:LOCALAPPDATA "qlite-build\sdk-buildtools-$ver"
  $tool = Join-Path $cache "bin\10.0.26100.0\x64\makeappx.exe"
  if (-not (Test-Path $tool)) {
    New-Item -ItemType Directory -Force -Path $cache | Out-Null
    $nupkg = Join-Path $cache "buildtools.zip"
    Write-Host "Fetching the Windows SDK build tools $ver from nuget.org"
    Invoke-WebRequest -UseBasicParsing -OutFile $nupkg `
      "https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.buildtools/$ver/microsoft.windows.sdk.buildtools.$ver.nupkg"
    $got = (Get-FileHash -Algorithm SHA256 $nupkg).Hash.ToLower()
    if ($got -ne $sha) { Remove-Item $nupkg; throw "build tools package hash $got, expected $sha" }
    Expand-Archive -Path $nupkg -DestinationPath $cache -Force
    Remove-Item $nupkg
  }
  return $tool
}

$stage = if ($LooseDir) { $LooseDir } else { Join-Path ([IO.Path]::GetTempPath()) "qlite-msix-$PID" }
if (-not (Test-Path $stage)) {
  New-Item -ItemType Directory -Path $stage | Out-Null
} elseif (Get-ChildItem -Force $stage | Select-Object -First 1) {
  throw "$stage is not empty"
}
try {
  Copy-Item -LiteralPath $Exe -Destination (Join-Path $stage "qlite.exe")
  Copy-Item -LiteralPath $Pdfium -Destination (Join-Path $stage "pdfium.dll")
  Copy-Item -LiteralPath (Join-Path $Root "LICENSE") -Destination (Join-Path $stage "LICENSE.txt")
  Copy-Item -LiteralPath (Join-Path $Root "THIRD-PARTY-NOTICES.txt") -Destination $stage
  Copy-Item -Recurse -LiteralPath (Join-Path $Root "packaging\msix\Assets") -Destination (Join-Path $stage "Assets")

  $esc = { param($s) [Security.SecurityElement]::Escape($s) }
  $manifest = (Get-Content -Raw (Join-Path $Root "packaging\msix\AppxManifest.xml")).
    Replace('$IdentityName$', (& $esc $IdentityName)).
    Replace('$Publisher$', (& $esc $Publisher)).
    Replace('$PublisherDisplayName$', (& $esc $PublisherDisplayName)).
    Replace('$Version$', $Version)
  [IO.File]::WriteAllText((Join-Path $stage "AppxManifest.xml"), $manifest, (New-Object Text.UTF8Encoding $false))

  $tool = Find-MakeAppx
  # resources.pri maps Assets\X.png to the scale and targetsize variants on disk.
  $makePri = Join-Path (Split-Path -Parent $tool) "makepri.exe"
  $priConfig = Join-Path ([IO.Path]::GetTempPath()) "qlite-priconfig-$PID.xml"
  & $makePri createconfig /cf $priConfig /dq en-US /pv 10.0.0 /o | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "MakePri createconfig failed ($LASTEXITCODE)" }
  # One resources.pri holding every scale: without this MakePri splits the 200% logos into a
  # resources.scale-200.pri meant for a resource package, which a single .msix doesn't have.
  [xml]$cfg = Get-Content -Raw $priConfig
  $pk = $cfg.SelectSingleNode("//packaging")
  if ($pk) { $null = $pk.ParentNode.RemoveChild($pk); $cfg.Save($priConfig) }
  & $makePri new /pr $stage /cf $priConfig /mn (Join-Path $stage "AppxManifest.xml") /of (Join-Path $stage "resources.pri") /o | Out-Null
  $priExit = $LASTEXITCODE
  Remove-Item $priConfig -ErrorAction SilentlyContinue
  if ($priExit -ne 0) { throw "MakePri new failed ($priExit)" }
  if ($LooseDir) {
    Write-Host "Package files in $LooseDir ($Version, $IdentityName)"
    return
  }
  # MakeAppx from the nuget build tools finds its side-by-side DLLs only when started from its
  # own folder, so run it there with full paths.
  $Out = [IO.Path]::GetFullPath([IO.Path]::Combine((Get-Location).Path, $Out))
  Push-Location (Split-Path -Parent $tool)
  try {
    & $tool pack /o /h SHA256 /d $stage /p $Out
    $packExit = $LASTEXITCODE
  } finally {
    Pop-Location
  }
  if ($packExit -ne 0) { throw "MakeAppx failed ($packExit)" }
  $hash = (Get-FileHash -Algorithm SHA256 $Out).Hash.ToLower()
  Write-Host "$Out  $Version  $IdentityName  sha256 $hash"
} finally {
  if (-not $LooseDir) { Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue }
}
