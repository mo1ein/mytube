:; windows_stub=$(cat <<'MYTUBE_WINDOWS'
@echo off
setlocal
set "MYTUBE_VERSION=1.3.1"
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
    if [ -n "$lock" ]; then rm -f "$lock"; fi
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

install_linux_package() {
    # APT uses an unprivileged account to read local packages.
    if [ "$1" = apt-get ]; then
        chmod 755 "$work"
        chmod 644 "$work/$asset"
    fi
    if [ "$(id -u)" -eq 0 ]; then
        "$@" "$work/$asset"
    else
        sudo "$@" "$work/$asset"
    fi
}

latest_version() {
    releases=https://github.com/mo1ein/mytube/releases
    latest=$(curl --disable --fail --silent --show-error --head --location \
        --proto '=https' --proto-redir '=https' --max-time 30 --retry 2 \
        --output /dev/null --write-out '%{url_effective}' "$releases/latest") || return 1
    case "$latest" in
        "$releases"/tag/v*) version=${latest#"$releases/tag/v"} ;;
        *) return 1 ;;
    esac
    printf '%s\n' "$version" | /usr/bin/grep -Ex '[0-9]+\.[0-9]+\.[0-9]+'
}

is_mytube_app() {
    [ ! -L "$1" ] && [ -d "$1" ] &&
        [ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$1/Contents/Info.plist" 2>/dev/null)" = app.mytube.desktop ]
}

macos_install() {
    source=$1
    user_dir=${MYTUBE_APPLICATIONS_DIR:-"$HOME/Applications"}
    user_app="$user_dir/MyTube.app"
    system_app="${MYTUBE_SYSTEM_APPLICATIONS_DIR:-/Applications}/MyTube.app"
    # A custom directory is an isolated installation unless a second directory is provided.
    if [ "${MYTUBE_APPLICATIONS_DIR:-}" ] && [ -z "${MYTUBE_SYSTEM_APPLICATIONS_DIR:-}" ]; then
        system_app=$user_app
    fi
    mkdir -p "$user_dir"
    if ! /usr/bin/shlock -p "$$" -f "$user_dir/.mytube-install.lock"; then
        echo 'Another MyTube installer is running.' >&2
        return 1
    fi
    lock="$user_dir/.mytube-install.lock"

    destination=${MYTUBE_UPDATE_DESTINATION:-}
    if [ -z "$destination" ]; then
        if is_mytube_app "$system_app"; then destination=$system_app; else destination=$user_app; fi
    fi
    if { [ -e "$destination" ] || [ -L "$destination" ]; } && ! is_mytube_app "$destination"; then
        echo "A different app already exists at $destination" >&2
        return 1
    fi
    duplicate=
    if [ ! "$user_app" -ef "$system_app" ]; then
        if [ "$destination" -ef "$system_app" ] && is_mytube_app "$user_app"; then
            duplicate=$user_app
        elif [ "$destination" -ef "$user_app" ] && is_mytube_app "$system_app"; then
            duplicate=$system_app
        fi
    fi

    stage=$(mktemp -d "$(dirname "$destination")/.mytube.XXXXXX")
    /usr/bin/ditto "$source" "$stage/MyTube.app"
    /usr/bin/codesign --verify --deep --strict "$stage/MyTube.app"
    if ! is_mytube_app "$stage/MyTube.app"; then
        echo 'The installer does not contain a MyTube app.' >&2
        return 1
    fi
    incoming=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$stage/MyTube.app/Contents/Info.plist")
    for app in "$destination" "$duplicate"; do
        if ! is_mytube_app "$app"; then continue; fi
        installed=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist")
        newest=$(printf '%s\n' "$incoming" "$installed" | LC_ALL=C /usr/bin/sort -V | tail -n 1)
        if [ "$incoming" != "$newest" ]; then
            printf 'MyTube %s is already installed at %s. Download the latest release before reinstalling.\n' "$installed" "$app" >&2
            return 1
        fi
    done
    if [ -n "$duplicate" ] && [ ! -w "$(dirname "$duplicate")" ]; then
        echo "The installer does not have permission to move $duplicate to Trash." >&2
        return 1
    fi

    # Replace the complete bundle before moving any duplicate to Trash.
    /usr/bin/osascript -l JavaScript - "$stage/MyTube.app" "$destination" "$duplicate" <<'INSTALL_APP'
ObjC.import('Foundation')
function run([source, destination, duplicate]) {
    const files = $.NSFileManager.defaultManager
    const app = $.NSURL.fileURLWithPath(source)
    const target = $.NSURL.fileURLWithPath(destination)
    const error = Ref()
    const installed = files.fileExistsAtPath(destination)
        ? files.replaceItemAtURLWithItemAtURLBackupItemNameOptionsResultingItemURLError(target, app, $(), 0, Ref(), error)
        : files.moveItemAtURLToURLError(app, target, error)
    if (!installed) throw Error(ObjC.unwrap(error[0].localizedDescription))
    if (duplicate && !files.trashItemAtURLResultingItemURLError($.NSURL.fileURLWithPath(duplicate), Ref(), Ref())) {
        throw Error(`Installed ${destination}, but could not move ${duplicate} to Trash`)
    }
}
INSTALL_APP
    printf 'Installed %s (%s)\n' "$destination" "$incoming"
}

# Bash reads the entire function before running a streamed installer.
install_mytube() {
    version=$(printf '%s\n' "$windows_stub" | sed -n 's/^set "MYTUBE_VERSION=\([^"]*\)".*/\1/p')
    work=$(mktemp -d)
    mountpoint=
    stage=
    lock=
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
    case "$(uname -s)" in
        Darwin)
            if [ "$(uname -m)" != arm64 ] && [ "$(sysctl -in sysctl.proc_translated 2>/dev/null)" != 1 ]; then
                echo "MyTube requires an Apple silicon Mac." >&2
                exit 1
            fi
            if [ "${MYTUBE_INSTALL_APP:-}" ] && [ -z "${MYTUBE_UPDATE_DMG:-}" ]; then
                macos_install "$MYTUBE_INSTALL_APP"
                return
            fi
            if [ -z "${MYTUBE_RELEASE:-}${MYTUBE_UPDATE_DMG:-}" ]; then
                version=$(latest_version) || { echo 'Could not find the latest MyTube release.' >&2; exit 1; }
            fi
            asset="mytube-$version-macos-arm64.dmg"
            ;;
        Linux)
            if [ "$(uname -m)" != x86_64 ]; then
                echo "MyTube's Linux release requires x86-64." >&2
                exit 1
            fi
            if command -v apt-get >/dev/null && command -v dpkg >/dev/null &&
               [ "$(dpkg --print-architecture)" = amd64 ]; then
                asset="mytube_${version}_amd64.deb"
            elif command -v pacman >/dev/null; then
                asset="mytube-$version-1-x86_64.pkg.tar.zst"
            elif command -v dnf >/dev/null; then
                asset="mytube-$version-1.x86_64.rpm"
            else
                echo "MyTube requires APT, pacman, or DNF on Linux." >&2
                exit 1
            fi
            ;;
        MINGW*|MSYS*|CYGWIN*)
            printf '%s\n' "$windows_stub" > "$work/install-mytube.cmd"
            MYTUBE_CMD=$(cygpath -aw "$work/install-mytube.cmd")
            export MYTUBE_CMD
            powershell.exe -NoLogo -NoProfile -Command '& $env:MYTUBE_CMD; exit $LASTEXITCODE'
            exit
            ;;
        *) echo "MyTube supports Apple silicon macOS, Windows x64, and Linux x86-64." >&2; exit 1 ;;
    esac

    release=${MYTUBE_RELEASE:-"https://github.com/mo1ein/mytube/releases/download/v$version"}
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
            macos_install "$mountpoint/MyTube.app"
            ;;
        *.deb) install_linux_package apt-get install ;;
        *.pkg.tar.zst) install_linux_package pacman -U ;;
        *.rpm) install_linux_package dnf install ;;
    esac
}

# When bash reads this script from a pipe, let package managers prompt on the terminal.
if [ "${0##*/}" = bash ] && [ ! -t 0 ] && ( : </dev/tty ) 2>/dev/null; then
    install_mytube </dev/tty
else
    install_mytube
fi
