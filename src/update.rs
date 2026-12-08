use std::{
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use anyhow::{Context as _, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::media::quiet_command;

pub const RELEASES: &str = "https://github.com/mo1ein/mytube/releases";
const LATEST: &str = "https://api.github.com/repos/mo1ein/mytube/releases/latest";
static RESTART: OnceLock<PathBuf> = OnceLock::new();

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: u64,
    state: String,
}

#[derive(Clone)]
pub struct Release {
    pub version: Version,
    name: String,
    digest: String,
    size: u64,
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy)]
enum LinuxPackage {
    Deb,
    Arch,
    Rpm,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxPackage {
    fn filename(self, version: &Version) -> String {
        match self {
            Self::Deb => format!("mytube_{version}_amd64.deb"),
            Self::Arch => format!("mytube-{version}-1-x86_64.pkg.tar.zst"),
            Self::Rpm => format!("mytube-{version}-1.x86_64.rpm"),
        }
    }

    #[cfg(target_os = "linux")]
    fn detect() -> Option<Self> {
        [Self::Deb, Self::Arch, Self::Rpm]
            .into_iter()
            .find(|package| Path::new(package.install_args()[0]).is_file())
    }

    #[cfg(target_os = "linux")]
    fn install_args(self) -> &'static [&'static str] {
        match self {
            Self::Deb => &["/usr/bin/apt-get", "install", "-y"],
            Self::Arch => &["/usr/bin/pacman", "-U", "--noconfirm"],
            Self::Rpm => &["/usr/bin/dnf", "install", "-y"],
        }
    }
}

fn release_filename(version: &Version) -> Option<String> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Some(format!("mytube-{version}-macos-arm64.dmg"));
    }
    if cfg!(all(windows, target_arch = "x86_64")) {
        return Some(format!("mytube-{version}-windows-x64.zip"));
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        LinuxPackage::detect().map(|package| package.filename(version))
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        None
    }
}

fn select_release(
    json: &[u8],
    installed: &Version,
    filename: impl FnOnce(&Version) -> Option<String>,
) -> Result<Option<Release>> {
    let release: GithubRelease = serde_json::from_slice(json)?;
    let version = Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .context("Expected a version tag")?,
    )?;
    if release.draft
        || release.prerelease
        || !version.pre.is_empty()
        || !version.cmp_precedence(installed).is_gt()
    {
        return Ok(None);
    }
    let Some(name) = filename(&version) else {
        return Ok(None);
    };
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == name && a.state == "uploaded" && a.size > 0)
        .context("Release asset is not available yet")?;
    let digest = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Release has no SHA-256 checksum")?
        .to_ascii_lowercase();
    Ok(Some(Release {
        version,
        name,
        digest,
        size: asset.size,
    }))
}

fn curl() -> Command {
    #[cfg(windows)]
    let path =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32/curl.exe");
    #[cfg(not(windows))]
    let path = PathBuf::from("/usr/bin/curl");
    let mut cmd = quiet_command(&path);
    cmd.args([
        "--disable",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "10",
        "--user-agent",
        concat!("MyTube/", env!("CARGO_PKG_VERSION")),
    ]);
    cmd
}

fn run(command: &mut Command) -> Result<Vec<u8>> {
    let result = command.stdin(Stdio::null()).output()?;
    if !result.status.success() {
        let message = String::from_utf8_lossy(&result.stderr);
        bail!(
            "{}",
            if message.trim().is_empty() {
                result.status.to_string()
            } else {
                message.trim().to_owned()
            }
        );
    }
    Ok(result.stdout)
}

pub fn check() -> Result<Option<Release>> {
    let response = run(curl().args(["--max-time", "25", "--max-filesize", "2097152", LATEST]))?;
    select_release(
        &response,
        &Version::parse(env!("CARGO_PKG_VERSION"))?,
        release_filename,
    )
}

// Only replace the installed application. A source build can still show release notes.
pub fn installation() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    {
        let bundle = exe.ancestors().nth(3)?;
        if bundle.extension()? == "app" && exe == bundle.join("Contents/MacOS/mytube") {
            return Some(bundle.to_owned());
        }
    }
    #[cfg(target_os = "linux")]
    if exe == Path::new("/usr/bin/mytube")
        && Path::new("/usr/bin/pkexec").is_file()
        && LinuxPackage::detect().is_some()
    {
        return Some(exe);
    }
    #[cfg(windows)]
    {
        let directory = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs/MyTube");
        if std::fs::canonicalize(directory.join("mytube.exe")).ok()? == exe.canonicalize().ok()? {
            return Some(directory);
        }
    }
    None
}

fn verify(path: &Path, release: &Release) -> Result<()> {
    let mut file = File::open(path)?;
    ensure!(
        file.metadata()?.len() == release.size,
        "Incomplete update download"
    );
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == release.digest,
        "Update checksum mismatch"
    );
    Ok(())
}

pub fn install(release: &Release, destination: &Path) -> Result<()> {
    #[cfg(windows)]
    let work = tempfile::tempdir_in(
        destination
            .parent()
            .context("Missing installation directory")?,
    )?;
    #[cfg(not(windows))]
    let work = tempfile::tempdir()?;
    let asset = work.path().join(&release.name);
    let url = format!("{RELEASES}/download/v{}/{}", release.version, release.name);
    run(curl()
        .args([
            "--max-time",
            "900",
            "--retry",
            "2",
            "--max-filesize",
            &release.size.to_string(),
            "--output",
        ])
        .arg(&asset)
        .arg(url))?;
    verify(&asset, release)?;

    #[cfg(target_os = "macos")]
    {
        let script = work.path().join("install.sh");
        std::fs::write(&script, include_bytes!("../packaging/install.sh"))?;
        run(Command::new("/bin/sh")
            .arg(script)
            .env("MYTUBE_UPDATE_DMG", asset)
            .env("MYTUBE_UPDATE_DESTINATION", destination))?;
        let _ = RESTART.set(destination.to_owned());
    }
    #[cfg(target_os = "linux")]
    {
        let package = LinuxPackage::detect().context("Could not find APT, pacman, or DNF")?;
        ensure!(
            release.name == package.filename(&release.version),
            "The update does not match the system package manager"
        );
        run(Command::new("/usr/bin/pkexec")
            .args(package.install_args())
            .arg(asset))?;
        let _ = RESTART.set(destination.to_owned());
    }
    #[cfg(windows)]
    {
        let powershell =
            PathBuf::from(std::env::var_os("SystemRoot").context("Missing Windows directory")?)
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let script = work.path().join("update.ps1");
        std::fs::write(&script, include_bytes!("../packaging/update-windows.ps1"))?;
        let invoke = || {
            let mut command = quiet_command(&powershell);
            command
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&script);
            command
        };
        run(invoke().arg("-Archive").arg(&asset))?;
        invoke()
            .arg("-Destination")
            .arg(destination)
            .arg("-ParentId")
            .arg(std::process::id().to_string())
            // A Windows process holds its working directory open. The helper must live outside the app.
            .current_dir(
                destination
                    .parent()
                    .context("Missing installation directory")?,
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let _ = work.keep(); // The helper owns cleanup once the running executable exits.
    }
    Ok(())
}

pub fn restart_if_updated() -> std::io::Result<()> {
    if let Some(path) = RESTART.get() {
        #[cfg(target_os = "macos")]
        Command::new("/usr/bin/open").arg("-n").arg(path).spawn()?;
        #[cfg(not(target_os = "macos"))]
        Command::new(path).spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_only_a_newer_stable_release_with_a_complete_platform_asset() {
        let assets: Vec<_> = [
            "mytube-1.10.0-macos-arm64.dmg",
            "mytube-1.10.0-windows-x64.zip",
            "mytube_1.10.0_amd64.deb",
            "mytube-1.10.0-1-x86_64.pkg.tar.zst",
            "mytube-1.10.0-1.x86_64.rpm",
        ]
            .into_iter().map(|name| json!({"name":name,"size":3,"state":"uploaded","digest":format!("sha256:{:x}", Sha256::digest(b"abc"))})).collect();
        let mut metadata =
            json!({"tag_name":"v1.10.0","prerelease":false,"draft":false,"assets":assets});
        let select = |m: &serde_json::Value, version| {
            select_release(
                &serde_json::to_vec(m).unwrap(),
                &Version::parse(version).unwrap(),
                |version| Some(LinuxPackage::Deb.filename(version)),
            )
        };
        let release = select(&metadata, "1.9.0").unwrap().unwrap();
        assert_eq!(release.version, Version::new(1, 10, 0));
        for (package, expected) in [
            (LinuxPackage::Deb, "mytube_1.10.0_amd64.deb"),
            (LinuxPackage::Arch, "mytube-1.10.0-1-x86_64.pkg.tar.zst"),
            (LinuxPackage::Rpm, "mytube-1.10.0-1.x86_64.rpm"),
        ] {
            let selected = select_release(
                &serde_json::to_vec(&metadata).unwrap(),
                &Version::new(1, 9, 0),
                |version| Some(package.filename(version)),
            )
            .unwrap()
            .unwrap();
            assert_eq!(selected.name, expected);
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"abc").unwrap();
        verify(file.path(), &release).unwrap();
        std::fs::write(file.path(), b"abd").unwrap();
        assert!(verify(file.path(), &release).is_err());
        std::fs::write(file.path(), b"ab").unwrap();
        assert!(verify(file.path(), &release).is_err());
        assert!(select(&metadata, "1.10.0").unwrap().is_none());
        assert!(select(&metadata, "2.0.0").unwrap().is_none());
        for flag in ["draft", "prerelease"] {
            metadata[flag] = json!(true);
            assert!(select(&metadata, "1.0.0").unwrap().is_none());
            metadata[flag] = json!(false);
        }
        for asset in metadata["assets"].as_array_mut().unwrap() {
            asset["digest"] = json!(null);
        }
        assert!(select(&metadata, "1.0.0").is_err());
    }
}
