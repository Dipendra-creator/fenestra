//! Updating Fenestra itself from its GitHub releases.
//!
//! [`latest`] asks GitHub for the newest release. Nothing is downloaded until
//! the person asks. Then [`download`] fetches this computer's file and the
//! release's `SHA256SUMS` over HTTPS from GitHub only, and [`verify`] checks
//! the file's size and SHA-256 against them. [`install`] unpacks it next to
//! the running copy and swaps the two by renaming, so a failure at any step
//! leaves the old Fenestra in place and working. The new copy starts after
//! this one quits.
//!
//! What this can't do: releases aren't signed with a key, so the check proves
//! the file is the one GitHub serves for that release, not who built it. On
//! a Mac the app is signed ad hoc and not notarized, like the downloads.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const REPO: &str = "Dipendra-creator/fenestra";

/// The version of this build.
pub fn current() -> (u64, u64, u64) {
    // Development builds can pretend to be older, to try the update window.
    if cfg!(debug_assertions) {
        if let Some(v) = std::env::var("FENESTRA_PRETEND_VERSION")
            .ok()
            .and_then(|v| parse_version(&v))
        {
            return v;
        }
    }
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0))
}

/// "v1.2.3" or "1.2.3" → (1, 2, 3). Pre-releases ("1.2.3-beta") don't count.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    if s.contains('-') {
        return None;
    }
    let mut it = s.split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next()??, it.next().unwrap_or(Some(0))?))
}

pub fn version_text(v: (u64, u64, u64)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: (u64, u64, u64),
    pub tag: String,
    /// The release's own page, for reading what changed.
    pub page: String,
    pub notes: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn newer_than(&self, v: (u64, u64, u64)) -> bool {
        self.version > v
    }

    /// This computer's file, and the checksums.
    pub fn files(&self) -> anyhow::Result<(&Asset, &Asset)> {
        let name = asset_name()
            .ok_or_else(|| anyhow!("There's no download for this kind of computer."))?;
        let file = self
            .assets
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| anyhow!("This release has no {name}."))?;
        let sums = self
            .assets
            .iter()
            .find(|a| a.name == "SHA256SUMS")
            .ok_or_else(|| {
                anyhow!("This release has no checksums, so Fenestra won't install it by itself. Download it from GitHub instead.")
            })?;
        Ok((file, sums))
    }
}

/// The release file for this computer.
pub fn asset_name() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("Fenestra-macos-arm64.zip")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("Fenestra-macos-x64.zip")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("Fenestra-windows-x64.zip")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("Fenestra-linux-x64.tar.gz")
    } else {
        None
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

pub fn parse_release(json: &str) -> anyhow::Result<Release> {
    let r: GhRelease = serde_json::from_str(json)?;
    if r.draft || r.prerelease {
        bail!("not a published release");
    }
    let version = parse_version(&r.tag_name).ok_or_else(|| anyhow!("odd tag {}", r.tag_name))?;
    Ok(Release {
        version,
        tag: r.tag_name,
        page: r.html_url,
        notes: r.body.unwrap_or_default(),
        assets: r
            .assets
            .into_iter()
            .map(|a| Asset {
                name: a.name,
                url: a.browser_download_url,
                size: a.size,
            })
            .collect(),
    })
}

fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("Fenestra/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .https_only(true)
        .build()?)
}

/// The newest published release on GitHub.
pub async fn latest() -> anyhow::Result<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut req = client()?
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20));
    // GitHub allows 60 unsigned checks an hour per network. Shared machines,
    // like CI runners, can pass a token to get past that; it goes to
    // api.github.com only.
    if let Ok(token) = std::env::var("FENESTRA_GITHUB_TOKEN") {
        if !token.trim().is_empty() {
            req = req.bearer_auth(token.trim());
        }
    }
    let res = req.send().await.context("Couldn't reach GitHub")?;
    let status = res.status();
    if status.as_u16() == 403 || status.as_u16() == 429 {
        bail!("GitHub is limiting update checks from this network for now. Try again in an hour.");
    }
    if !status.is_success() {
        bail!("GitHub answered {status}");
    }
    parse_release(&res.text().await?)
}

/// Downloads come only from GitHub, over HTTPS.
pub fn trusted_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
    host == "github.com"
        || host == "objects.githubusercontent.com"
        || host == "release-assets.githubusercontent.com"
}

/// Saves `asset` to `dest`, calling `progress(done, total)` as it goes.
pub async fn download(
    asset: &Asset,
    dest: &Path,
    progress: impl Fn(u64, u64) + Send,
) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;
    if !trusted_url(&asset.url) {
        bail!("That download isn't on GitHub, so Fenestra won't fetch it.");
    }
    let mut res = client()?
        .get(&asset.url)
        .timeout(Duration::from_secs(30 * 60))
        .send()
        .await
        .context("Couldn't download the update")?;
    // Redirects must stay on GitHub too.
    if !trusted_url(res.url().as_str()) {
        bail!("The download moved away from GitHub, so Fenestra stopped.");
    }
    if !res.status().is_success() {
        bail!("GitHub answered {} for {}", res.status(), asset.name);
    }
    let mut file = tokio::fs::File::create(dest).await?;
    let mut done = 0u64;
    while let Some(chunk) = res.chunk().await? {
        done += chunk.len() as u64;
        if done > asset.size.max(1) * 2 + 1_000_000 {
            bail!("The download is bigger than GitHub said.");
        }
        file.write_all(&chunk).await?;
        progress(done, asset.size);
    }
    file.flush().await?;
    Ok(())
}

/// `<hex>  <name>` lines, as `sha256sum` writes them.
pub fn parse_sums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let hash = p.next()?.to_lowercase();
            let name = p.next()?.trim_start_matches('*').to_string();
            (hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
                .then_some((name, hash))
        })
        .collect()
}

pub fn sha256_file(path: &Path) -> anyhow::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Checks a downloaded file against the release's size and checksum.
pub fn verify(file: &Path, asset: &Asset, sums: &str) -> anyhow::Result<()> {
    let len = std::fs::metadata(file)?.len();
    if asset.size > 0 && len != asset.size {
        bail!(
            "The download is {len} bytes, but GitHub said {}. Nothing was changed.",
            asset.size
        );
    }
    let want = parse_sums(sums)
        .into_iter()
        .find(|(n, _)| n == &asset.name)
        .map(|(_, h)| h)
        .ok_or_else(|| {
            anyhow!(
                "The checksums don't list {}. Nothing was changed.",
                asset.name
            )
        })?;
    let got = sha256_file(file)?;
    if got != want {
        bail!("The download doesn't match its checksum. Nothing was changed.");
    }
    Ok(())
}

/// Where this copy of Fenestra lives, and what an update replaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A Mac app bundle (the folder ending in .app).
    MacApp(PathBuf),
    /// A single program file (Windows and Linux).
    Program(PathBuf),
}

impl Place {
    pub fn path(&self) -> &Path {
        match self {
            Place::MacApp(p) | Place::Program(p) => p,
        }
    }
}

/// Works out what to replace from the running program's path. A Mac app
/// that macOS runs from a read-only copy (App Translocation, when it was
/// opened straight from Downloads) is installed into Applications instead.
pub fn place_of(exe: &Path) -> anyhow::Result<(Place, Option<String>)> {
    if cfg!(target_os = "macos") {
        let bundle = exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or_else(|| anyhow!("Fenestra isn't running from Fenestra.app, so it can't update itself. Download the new version from GitHub."))?
            .to_path_buf();
        if bundle.to_string_lossy().contains("/AppTranslocation/") {
            let apps = PathBuf::from("/Applications");
            let target = if writable(&apps) {
                apps.join("Fenestra.app")
            } else {
                let home = dirs::home_dir().ok_or_else(|| anyhow!("no home folder"))?;
                home.join("Applications").join("Fenestra.app")
            };
            let note = format!(
                "macOS was running Fenestra from a temporary copy, so the new version goes into {}. Open it from there from now on.",
                target.parent().unwrap_or(&target).display()
            );
            return Ok((Place::MacApp(target), Some(note)));
        }
        return Ok((Place::MacApp(bundle), None));
    }
    Ok((Place::Program(exe.to_path_buf()), None))
}

/// True when a new file can be made in `dir`.
pub fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".fenestra-write-test-{}", std::process::id()));
    match std::fs::create_dir(&probe) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&probe);
            true
        }
        Err(_) => false,
    }
}

fn run(cmd: &mut Command) -> anyhow::Result<()> {
    let out = cmd
        .output()
        .with_context(|| format!("couldn't run {:?}", cmd.get_program()))?;
    if !out.status.success() {
        bail!(
            "{:?} failed: {}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Unpacks a release file into `into` with the system's own tools: `ditto`
/// on a Mac, `tar` elsewhere (Windows 10 and later have it).
pub fn unpack(archive: &Path, into: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(into)?;
    if cfg!(target_os = "macos") {
        run(Command::new("ditto")
            .arg("-x")
            .arg("-k")
            .arg(archive)
            .arg(into))
    } else if archive.to_string_lossy().ends_with(".tar.gz") {
        run(Command::new("tar")
            .arg("-xzf")
            .arg(archive)
            .arg("-C")
            .arg(into))
    } else {
        run(Command::new("tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(into))
    }
}

/// A folder (`dir_wanted`) or a file called `name`, up to `depth` levels down.
fn find(dir: &Path, name: &str, dir_wanted: bool, depth: usize) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == name) && p.is_dir() == dir_wanted {
            return Some(p);
        }
        if depth > 0 && p.is_dir() {
            if let Some(f) = find(&p, name, dir_wanted, depth - 1) {
                return Some(f);
            }
        }
    }
    None
}

/// What [`install`] did.
#[derive(Debug)]
pub struct Installed {
    /// What to start after this copy quits.
    pub launch: PathBuf,
    /// The previous copy, kept until the new one starts.
    pub old: Option<PathBuf>,
    /// Something to tell the person, such as a new place.
    pub note: Option<String>,
}

/// Puts the new version from `archive` (already verified) in place of
/// `place`. Everything is unpacked beside it first, then swapped in by
/// renaming; if the swap fails, the old copy is put back.
pub fn install(archive: &Path, place: &Place, note: Option<String>) -> anyhow::Result<Installed> {
    let target = place.path().to_path_buf();
    let dir = target
        .parent()
        .ok_or_else(|| anyhow!("odd install path"))?
        .to_path_buf();
    std::fs::create_dir_all(&dir).ok();
    if !writable(&dir) {
        bail!(
            "Fenestra can't write to {}, so it can't replace itself there. Move Fenestra to a folder you own (on a Mac, Applications) or download the new version from GitHub.",
            dir.display()
        );
    }
    let stage = dir.join(format!(".fenestra-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    let result = (|| -> anyhow::Result<Installed> {
        unpack(archive, &stage)?;
        let new = match place {
            Place::MacApp(_) => {
                let app = find(&stage, "Fenestra.app", true, 1)
                    .ok_or_else(|| anyhow!("The download has no Fenestra.app."))?;
                if !app.join("Contents/MacOS/fenestra").is_file() {
                    bail!("The downloaded Fenestra.app is incomplete.");
                }
                // A file this program downloaded isn't quarantined, but a
                // copy made some other way may be.
                let _ = Command::new("xattr")
                    .args(["-dr", "com.apple.quarantine"])
                    .arg(&app)
                    .output();
                run(Command::new("codesign")
                    .args(["--verify", "--deep"])
                    .arg(&app))
                .context("The downloaded app's signature doesn't check out")?;
                app
            }
            Place::Program(_) => {
                let name = if cfg!(windows) {
                    "fenestra.exe"
                } else {
                    "fenestra"
                };
                let bin = find(&stage, name, false, 2)
                    .ok_or_else(|| anyhow!("The download has no {name}."))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
                }
                bin
            }
        };
        let old = target.exists().then(|| {
            let mut name = target.file_name().unwrap_or_default().to_os_string();
            name.push(format!(".old-{}", std::process::id()));
            dir.join(name)
        });
        if let Some(old) = &old {
            let _ = std::fs::remove_dir_all(old);
            let _ = std::fs::remove_file(old);
            std::fs::rename(&target, old).context("Couldn't move the old copy aside")?;
        }
        if let Err(e) = std::fs::rename(&new, &target) {
            if let Some(old) = &old {
                let _ = std::fs::rename(old, &target);
            }
            return Err(
                anyhow!(e).context("Couldn't put the new copy in place; the old one is back")
            );
        }
        Ok(Installed {
            launch: target.clone(),
            old,
            note: note.clone(),
        })
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// Downloads this computer's file from `release`, checks it, and installs
/// it over `place`. A temporary folder holds the download and is removed
/// whatever happens.
pub async fn fetch_and_install(
    release: &Release,
    place: &Place,
    note: Option<String>,
    progress: impl Fn(u64, u64) + Send,
) -> anyhow::Result<Installed> {
    let (file, sums) = release.files()?;
    let dir = std::env::temp_dir().join(format!("fenestra-update-{}", std::process::id()));
    tokio::fs::create_dir_all(&dir).await?;
    let result = async {
        let archive = dir.join(&file.name);
        let sums_file = dir.join("SHA256SUMS");
        download(sums, &sums_file, |_, _| {}).await?;
        download(file, &archive, progress).await?;
        let sums_text = tokio::fs::read_to_string(&sums_file).await?;
        verify(&archive, file, &sums_text)?;
        install(&archive, place, note)
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    result
}

/// Starts the new copy once this process (`pid`) has quit, then removes the
/// old copy. Detached, so it outlives this program.
pub fn relaunch_after_exit(installed: &Installed, pid: u32) -> anyhow::Result<()> {
    let launch = &installed.launch;
    if cfg!(windows) {
        // A running program can be renamed but not removed on Windows; the
        // old copy is removed the next time Fenestra starts.
        Command::new(launch).spawn()?;
        return Ok(());
    }
    let old = installed
        .old
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let start = if cfg!(target_os = "macos") {
        "open -n \"$2\""
    } else {
        "nohup \"$2\" >/dev/null 2>&1 &"
    };
    let script = format!(
        "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; [ -n \"$3\" ] && rm -rf \"$3\"; {start}"
    );
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("fenestra-update")
        .arg(pid.to_string())
        .arg(launch)
        .arg(old)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}

/// Removes copies left by an earlier update, at start-up.
pub fn clean_leftovers(exe: &Path) {
    if let Ok((place, _)) = place_of(exe) {
        clean_place(&place);
    }
}

fn clean_place(place: &Place) {
    let target = place.path();
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
        return;
    };
    let prefix = format!("{}.old-", name.to_string_lossy());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with(&prefix) || n.starts_with(".fenestra-update-") {
            let p = e.path();
            let _ = std::fs::remove_dir_all(&p);
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.6.0"), Some((0, 6, 0)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("v1.0.0-beta"), None);
        assert_eq!(parse_version("latest"), None);
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert!(current() >= (0, 6, 0));
    }

    #[test]
    fn reads_a_release() {
        let json = r#"{"tag_name":"v0.9.1","html_url":"https://github.com/x/y/releases/tag/v0.9.1","body":"Notes","draft":false,"prerelease":false,
          "assets":[{"name":"SHA256SUMS","browser_download_url":"https://github.com/x/y/releases/download/v0.9.1/SHA256SUMS","size":10},
                    {"name":"Fenestra-linux-x64.tar.gz","browser_download_url":"https://github.com/x/y/releases/download/v0.9.1/Fenestra-linux-x64.tar.gz","size":5}]}"#;
        let r = parse_release(json).unwrap();
        assert_eq!(r.version, (0, 9, 1));
        assert!(r.newer_than((0, 9, 0)) && !r.newer_than((0, 9, 1)));
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            let (f, s) = r.files().unwrap();
            assert_eq!(f.size, 5);
            assert_eq!(s.name, "SHA256SUMS");
        }
        assert!(
            parse_release(&json.replace("\"prerelease\":false", "\"prerelease\":true")).is_err()
        );
    }

    #[test]
    fn only_github() {
        assert!(trusted_url(
            "https://github.com/a/b/releases/download/v1/x.zip"
        ));
        assert!(trusted_url(
            "https://objects.githubusercontent.com/github-production-release-asset/1"
        ));
        assert!(trusted_url(
            "https://release-assets.githubusercontent.com/x"
        ));
        assert!(!trusted_url("http://github.com/a"));
        assert!(!trusted_url("https://github.com.evil.test/a"));
        assert!(!trusted_url("https://evil.test/github.com/a"));
    }

    #[test]
    fn checks_sums() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("Fenestra-linux-x64.tar.gz");
        std::fs::write(&f, b"hello").unwrap();
        let hash = sha256_file(&f).unwrap();
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        let asset = Asset {
            name: "Fenestra-linux-x64.tar.gz".into(),
            url: String::new(),
            size: 5,
        };
        let sums = format!("{hash}  Fenestra-linux-x64.tar.gz\n0000000000000000000000000000000000000000000000000000000000000000  other\n");
        assert!(verify(&f, &asset, &sums).is_ok());
        assert!(verify(
            &f,
            &Asset {
                size: 6,
                ..asset.clone()
            },
            &sums
        )
        .is_err());
        assert!(verify(&f, &asset, &sums.replace("2cf2", "3cf2")).is_err());
        assert!(verify(&f, &asset, "").is_err());
    }

    /// Builds a release file the way the release workflow does, installs it
    /// over a pretend copy of Fenestra, and checks a broken one changes
    /// nothing.
    #[test]
    fn installs_and_rolls_back() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let installed_dir = root.path().join("installed");
        std::fs::create_dir_all(&installed_dir).unwrap();
        let archive;
        let place;
        if cfg!(target_os = "macos") {
            // An old app, and a new one zipped with ditto.
            let mk = |base: &Path, version: &str| {
                let app = base.join("Fenestra.app");
                std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
                // A real program, so the signature sits inside the file as
                // it does in the release (a script keeps it in attributes
                // that a zip drops).
                std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/fenestra")).unwrap();
                std::fs::write(
                    app.join("Contents/Info.plist"),
                    format!(
                        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>fenestra</string>
<key>CFBundleIdentifier</key><string>dev.fenestra.test</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>
"#
                    ),
                )
                .unwrap();
                run(Command::new("codesign")
                    .args(["--force", "--deep", "--sign", "-"])
                    .arg(&app))
                .unwrap();
                app
            };
            let old = mk(&installed_dir, "1.0.0");
            let new = mk(&src, "2.0.0");
            archive = root.path().join("Fenestra-macos.zip");
            run(Command::new("ditto")
                .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
                .arg(&new)
                .arg(&archive))
            .unwrap();
            place = Place::MacApp(old);
        } else {
            let name = if cfg!(windows) {
                "fenestra.exe"
            } else {
                "fenestra"
            };
            std::fs::create_dir_all(src.join("fenestra")).unwrap();
            std::fs::write(src.join("fenestra").join(name), b"new version").unwrap();
            let old = installed_dir.join(name);
            std::fs::write(&old, b"old version").unwrap();
            if cfg!(windows) {
                // Like the release: the files at the top of the zip.
                archive = root.path().join("Fenestra-windows.zip");
                run(Command::new("tar")
                    .arg("-a")
                    .arg("-c")
                    .arg("-f")
                    .arg(&archive)
                    .arg("-C")
                    .arg(src.join("fenestra"))
                    .arg(name))
                .unwrap();
            } else {
                archive = root.path().join("Fenestra-linux.tar.gz");
                run(Command::new("tar")
                    .arg("-czf")
                    .arg(&archive)
                    .arg("-C")
                    .arg(&src)
                    .arg("fenestra"))
                .unwrap();
            }
            place = Place::Program(old);
        }
        let done = install(&archive, &place, None).unwrap();
        assert_eq!(done.launch, place.path());
        let old = done.old.clone().unwrap();
        assert!(
            old.exists(),
            "the old copy is kept until the new one starts"
        );
        if cfg!(target_os = "macos") {
            let plist = std::fs::read_to_string(place.path().join("Contents/Info.plist")).unwrap();
            assert!(plist.contains("2.0.0"));
        } else {
            assert_eq!(std::fs::read(place.path()).unwrap(), b"new version");
        }
        // Leftovers go at the next start.
        clean_place(&place);
        assert!(!old.exists());
        assert!(std::fs::read_dir(&installed_dir).unwrap().count() == 1);

        // A broken file changes nothing.
        let broken = root.path().join(if cfg!(target_os = "linux") {
            "broken.tar.gz"
        } else {
            "broken.zip"
        });
        std::fs::write(&broken, b"not an archive").unwrap();
        assert!(install(&broken, &place, None).is_err());
        assert!(place.path().exists());
        assert_eq!(
            std::fs::read_dir(&installed_dir).unwrap().count(),
            1,
            "nothing left behind"
        );
    }
}
