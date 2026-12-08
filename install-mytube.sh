: <<'MYTUBE_WINDOWS'
@echo off
setlocal
set "MYTUBE_VERSION=1.2.0"
if not defined MYTUBE_RELEASE set "MYTUBE_RELEASE=https://github.com/mo1ein/mytube/releases/download/v%MYTUBE_VERSION%"
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "if ('AMD64' -notin @($env:PROCESSOR_ARCHITECTURE, $env:PROCESSOR_ARCHITEW6432)) { throw 'MyTube requires Windows x64.' };" ^
  "$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString()));" ^
  "try {" ^
  "  $asset = 'mytube-' + $env:MYTUBE_VERSION + '-windows-x64.zip';" ^
  "  $zip = Join-Path $work.FullName $asset;" ^
  "  Write-Host ('Downloading ' + $asset);" ^
  "  curl.exe --fail --location --show-error --silent --retry 2 ($env:MYTUBE_RELEASE + '/' + $asset) -o $zip;" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'Could not download the MyTube release.' };" ^
  "  & (Join-Path $env:SystemRoot 'System32\tar.exe') -xf $zip -C $work.FullName;" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'Could not extract the MyTube release.' };" ^
  "  & (Join-Path $work.FullName 'Install MyTube.ps1');" ^
  "  Write-Host 'Installed MyTube. Open it from the Start menu.';" ^
  "} finally { Remove-Item -LiteralPath $work.FullName -Recurse -Force }"
exit /b %errorlevel%
MYTUBE_WINDOWS
# Use the same installer as the README and the macOS disk image.
set -eu
installer="$(dirname "$0")/packaging/install.sh"
if [ -f "$installer" ]; then
    exec /bin/sh "$installer"
fi

installer=$(mktemp)
trap 'rm -f "$installer"' EXIT
trap 'exit 1' HUP INT TERM
curl --fail --location --show-error --silent --retry 2 \
    https://raw.githubusercontent.com/mo1ein/mytube/main/packaging/install.sh -o "$installer"
/bin/sh "$installer"
