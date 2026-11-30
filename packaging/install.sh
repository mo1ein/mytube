:; windows_stub=$(cat <<'MYTUBE_WINDOWS'
@echo off
setlocal
set "MYTUBE_VERSION=1.1.0"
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
)
# cmd treats the first line as a label. sh keeps the batch launcher for Git Bash.
set -eu

cleanup() {
    if [ -n "$mountpoint" ]; then
        if [ "$use_diskutil" = yes ]; then
            diskutil eject "$mountpoint" || return 1
        else
            hdiutil detach "$mountpoint" || return 1
        fi
    fi
    if [ -n "$stage" ]; then rm -rf "$stage"; fi
    rm -rf "$work"
}

download() {
    url="$release/$asset"
    case "$url" in
        https://*|http://*)
            if command -v aria2c >/dev/null 2>&1 &&
               aria2c --no-conf --max-connection-per-server=4 --split=4 --min-split-size=4M \
                   --max-tries=2 --file-allocation=none --console-log-level=warn \
                   --dir="$work" --out="$asset" "$url"; then
                return 0
            fi
            ;;
    esac
    if [ -t 2 ]; then
        set -- --progress-bar
    else
        set -- --silent
    fi
    curl --fail --location --show-error "$@" --retry 2 "$url" -o "$work/$asset"
}

# Bash reads the entire function before running a streamed installer.
install_mytube() {
    version=$(printf '%s\n' "$windows_stub" | sed -n 's/^set "MYTUBE_VERSION=\([^"]*\)".*/\1/p')
    release=${MYTUBE_RELEASE:-"https://github.com/mo1ein/mytube/releases/download/v$version"}
    work=$(mktemp -d)
    mountpoint=
    stage=
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
    case "$(uname -s)" in
        Darwin)
            if [ "$(uname -m)" != arm64 ] && [ "$(sysctl -in sysctl.proc_translated 2>/dev/null)" != 1 ]; then
                echo "MyTube requires an Apple silicon Mac." >&2
                exit 1
            fi
            asset="mytube-$version-macos-arm64.dmg"
            ;;
        Linux)
            if ! command -v apt-get >/dev/null || ! command -v dpkg >/dev/null ||
               [ "$(dpkg --print-architecture)" != amd64 ]; then
                echo "The Linux release requires x86-64 Debian or Ubuntu with APT." >&2
                exit 1
            fi
            asset="mytube_${version}_amd64.deb"
            ;;
        MINGW*|MSYS*|CYGWIN*)
            printf '%s\n' "$windows_stub" > "$work/install-mytube.cmd"
            MYTUBE_CMD=$(cygpath -aw "$work/install-mytube.cmd")
            export MYTUBE_CMD
            powershell.exe -NoLogo -NoProfile -Command '& $env:MYTUBE_CMD; exit $LASTEXITCODE'
            exit
            ;;
        *) echo "MyTube supports macOS, Windows x64, and x86-64 Debian/Ubuntu." >&2; exit 1 ;;
    esac

    image="$work/$asset"
    if [ "${MYTUBE_UPDATE_DMG:-}" ] && [ "${asset##*.}" = dmg ]; then
        image=$MYTUBE_UPDATE_DMG
    else
        printf 'Downloading %s\n' "$asset"
        download
    fi
    case "$asset" in
        *.dmg)
            mkdir "$work/volume"
            if diskutil image attach --help >/dev/null 2>&1; then
                use_diskutil=yes
                diskutil image attach --readOnly --mountOptions nobrowse --mountPoint "$work/volume" "$image"
            else
                use_diskutil=no
                hdiutil attach -readonly -nobrowse -mountpoint "$work/volume" "$image"
            fi
            mountpoint="$work/volume"
            applications=${MYTUBE_APPLICATIONS_DIR:-"$HOME/Applications"}
            destination=${MYTUBE_UPDATE_DESTINATION:-"$applications/MyTube.app"}
            mkdir -p "$applications"
            stage=$(mktemp -d "$applications/.mytube.XXXXXX")
            /usr/bin/ditto "$mountpoint/MyTube.app" "$stage/MyTube.app"
            /usr/bin/codesign --verify --deep --strict "$stage/MyTube.app"
            if [ -e "$destination" ] || [ -L "$destination" ]; then
                bundle_id=$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$destination/Contents/Info.plist" 2>/dev/null || true)
                if [ -L "$destination" ] || [ "$bundle_id" != app.mytube.desktop ]; then
                    echo "A different app already exists at $destination" >&2
                    exit 1
                fi
            fi
            # Replace the complete bundle on upgrade, including any removed libraries.
            /usr/bin/osascript -l JavaScript - "$stage/MyTube.app" "$destination" <<'INSTALL_APP'
ObjC.import('Foundation')
function run([source, destination]) {
    const files = $.NSFileManager.defaultManager
    const app = $.NSURL.fileURLWithPath(source)
    const target = $.NSURL.fileURLWithPath(destination)
    const error = Ref()
    const installed = files.fileExistsAtPath(destination)
        ? files.replaceItemAtURLWithItemAtURLBackupItemNameOptionsResultingItemURLError(target, app, $(), 0, Ref(), error)
        : files.moveItemAtURLToURLError(app, target, error)
    if (!installed) throw Error(ObjC.unwrap(error[0].localizedDescription))
}
INSTALL_APP
            printf 'Installed %s\n' "$destination"
            ;;
        *.deb)
            if [ "$(id -u)" -eq 0 ]; then
                apt-get install "$work/$asset"
            else
                sudo apt-get install "$work/$asset"
            fi
            ;;
    esac
}

# When bash reads this script from a pipe, let package managers prompt on the terminal.
if [ "${0##*/}" = bash ] && [ ! -t 0 ] && ( : </dev/tty ) 2>/dev/null; then
    install_mytube </dev/tty
else
    install_mytube
fi
