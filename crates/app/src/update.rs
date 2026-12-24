//! Looks for new releases on GitHub. Downloads and installs only when asked.

use crate::model::Done;
use crate::panels::VERSION;
use eframe::egui::Context;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

const FEED: &str = "https://api.github.com/repos/TechSavageWorks/keymaster/releases/latest";
const ASSET: &str = "Keymaster.exe";
const ASSETS: &str = "https://github.com/TechSavageWorks/keymaster/releases/download/";
const LARGEST: u64 = 200 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    Current,
    Available(Release),
    Downloading(Release, u64),
    Ready(Release, PathBuf),
    Failed(String),
}

impl State {
    pub fn working(&self) -> bool {
        matches!(self, State::Checking | State::Downloading(..))
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(format!("Keymaster/{VERSION}"))
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .https_only(true)
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .build()
        .into()
}

fn send(tx: &Sender<Done>, ctx: &Context, s: State) {
    let _ = tx.send(Done::Update(Box::new(s)));
    ctx.request_repaint();
}

pub fn check(tx: Sender<Done>, ctx: Context) {
    std::thread::spawn(move || {
        let s = match agent().get(FEED).header("Accept", "application/vnd.github+json").call() {
            Ok(mut r) => match r.body_mut().read_json::<serde_json::Value>() {
                Ok(j) => read(&j, VERSION),
                Err(_) => State::Failed("The answer from GitHub could not be read. Try again later.".into()),
            },
            // No stable release has been published.
            Err(ureq::Error::StatusCode(404)) => State::Current,
            Err(ureq::Error::StatusCode(403 | 429)) => State::Failed("GitHub is limiting checks from this network. Try again in an hour.".into()),
            Err(_) => State::Failed("Could not reach GitHub to look for updates. Check your connection.".into()),
        };
        send(&tx, &ctx, s);
    });
}

fn read(j: &serde_json::Value, current: &str) -> State {
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let version = text(&j["tag_name"]).trim_start_matches('v').to_string();
    if !newer(&version, current) {
        return State::Current;
    }
    let asset = j["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == ASSET));
    let Some(a) = asset else {
        return State::Failed(format!("Version {version} has no download yet. Try again later."));
    };
    let r = Release {
        notes: plain(&text(&j["body"])),
        url: text(&a["browser_download_url"]),
        size: a["size"].as_u64().unwrap_or(0),
        sha256: text(&a["digest"]).trim_start_matches("sha256:").to_lowercase(),
        version,
    };
    if !r.url.starts_with(ASSETS) || r.sha256.len() != 64 || r.size == 0 || r.size > LARGEST {
        return State::Failed("The release could not be verified, so it was left alone.".into());
    }
    State::Available(r)
}

fn newer(a: &str, b: &str) -> bool {
    let p = |s: &str| -> Option<[u32; 3]> {
        let v: Vec<u32> = s.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
        v.try_into().ok()
    };
    matches!((p(a), p(b)), (Some(a), Some(b)) if a > b)
}

/// Release notes without Markdown marks.
fn plain(s: &str) -> String {
    s.lines()
        .map(|l| {
            let t = l.trim_start_matches('#').trim().replace("**", "").replace('`', "");
            match t.strip_prefix("- ").or(t.strip_prefix("* ")) {
                Some(x) => format!("•  {x}"),
                None => t,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join("Keymaster").join("updates");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

pub fn download(r: Release, tx: Sender<Done>, ctx: Context) {
    std::thread::spawn(move || {
        let s = match fetch(&r, |n| send(&tx, &ctx, State::Downloading(r.clone(), n))) {
            Ok(p) => State::Ready(r.clone(), p),
            Err(e) => State::Failed(e),
        };
        send(&tx, &ctx, s);
    });
}

fn fetch(r: &Release, progress: impl Fn(u64)) -> Result<PathBuf, String> {
    let to = folder().ok_or("No folder for the download could be made.")?.join("Keymaster-new.exe");
    let broken = |_| "The download was interrupted. Try again.".to_string();
    let mut body = agent().get(&r.url).call().map_err(|_| "The update could not be downloaded. Try again.".to_string())?;
    let mut from = body.body_mut().as_reader();
    let mut data = Vec::with_capacity(r.size as usize);
    let mut buf = vec![0u8; 256 << 10];
    loop {
        let n = from.read(&mut buf).map_err(broken)?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if data.len() as u64 > r.size {
            return Err("The download is larger than it should be, so it was thrown away.".into());
        }
        progress(data.len() as u64);
    }
    let sum: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if sum != r.sha256 {
        return Err("The download doesn't match the published release, so it was thrown away.".into());
    }
    if !data.starts_with(b"MZ") {
        return Err("The download isn't a Windows program, so it was thrown away.".into());
    }
    std::fs::write(&to, &data).map_err(|e| format!("The update could not be saved: {e}"))?;
    if !signed(&to) {
        let _ = std::fs::remove_file(&to);
        return Err("The update isn't signed by its publisher, so it was thrown away.".into());
    }
    Ok(to)
}

/// Swaps the running program for the new one and starts it. Windows allows a running
/// program to be renamed, so the old one stays beside it until the new one is up.
pub fn install(s: &State) -> Result<(), String> {
    let State::Ready(r, new) = s else { return Err("There is no update to install.".into()) };
    let data = std::fs::read(new).map_err(|e| format!("The update could not be read: {e}"))?;
    let sum: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if sum != r.sha256 {
        return Err("The update changed on disk, so it wasn't installed.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    swap(&exe, new)?;
    if let Err(e) = std::process::Command::new(&exe).spawn() {
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(old(&exe), &exe);
        return Err(format!("The new version did not start, so the old one was put back: {e}"));
    }
    Ok(())
}

fn old(exe: &Path) -> PathBuf {
    exe.with_extension("old")
}

fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    let no = |e: std::io::Error| format!("The program file could not be replaced: {e}. Is its folder read-only?");
    // Copy first, so the swap itself is two renames in one folder.
    let staged = exe.with_extension("new");
    std::fs::copy(new, &staged).map_err(no)?;
    let _ = std::fs::remove_file(old(exe));
    if let Err(e) = std::fs::rename(exe, old(exe)) {
        let _ = std::fs::remove_file(&staged);
        return Err(no(e));
    }
    if let Err(e) = std::fs::rename(&staged, exe) {
        let _ = std::fs::rename(old(exe), exe);
        return Err(no(e));
    }
    Ok(())
}

/// Removes the previous version once this one is running.
pub fn clean_up() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        if let Ok(e) = std::env::current_exe() {
            let _ = std::fs::remove_file(old(&e));
        }
        if let Some(d) = folder() {
            let _ = std::fs::remove_file(d.join("Keymaster-new.exe"));
        }
    });
}

/// Whether Windows trusts the file's signature.
#[cfg(windows)]
fn signed(p: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::WinTrust::*;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let mut file: WINTRUST_FILE_INFO = std::mem::zeroed();
        file.cbStruct = std::mem::size_of::<WINTRUST_FILE_INFO>() as u32;
        file.pcwszFilePath = wide.as_ptr();
        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let ok = WinVerifyTrust(std::ptr::null_mut(), &mut action, &mut data as *mut _ as *mut _) == 0;
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(std::ptr::null_mut(), &mut action, &mut data as *mut _ as *mut _);
        ok
    }
}

#[cfg(not(windows))]
fn signed(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn feed(tag: &str, url: &str, digest: &str) -> serde_json::Value {
        json!({"tag_name": tag, "body": "## New\n- **Fast** `cuts`", "assets": [
            {"name": "SHA256SUMS", "size": 9},
            {"name": "Keymaster.exe", "size": 1000, "browser_download_url": url, "digest": digest}]})
    }

    #[test]
    fn offers_only_newer_verified_releases() {
        let good = format!("{ASSETS}v2.1.0/Keymaster.exe");
        let sum = format!("sha256:{}", "a".repeat(64));
        match read(&feed("v2.1.0", &good, &sum), "2.0.9") {
            State::Available(r) => assert_eq!((r.version.as_str(), r.notes.as_str()), ("2.1.0", "New\n•  Fast cuts")),
            s => panic!("{s:?}"),
        }
        assert_eq!(read(&feed("v2.0.0", &good, &sum), "2.0.0"), State::Current);
        assert_eq!(read(&feed("v1.9.9", &good, &sum), "2.0.0"), State::Current);
        assert_eq!(read(&feed("v0.2.0-alpha.2", &good, &sum), "0.1.0"), State::Current);
        assert!(matches!(read(&feed("v2.1.0", "https://example.com/Keymaster.exe", &sum), "2.0.0"), State::Failed(_)));
        assert!(matches!(read(&feed("v2.1.0", &good, ""), "2.0.0"), State::Failed(_)));
    }

    #[test]
    fn swap_keeps_the_old_version_and_survives_failure() {
        let d = std::env::temp_dir().join(format!("keymaster-swap-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (exe, new) = (d.join("Keymaster.exe"), d.join("n.exe"));
        std::fs::write(&exe, "old").unwrap();
        assert!(swap(&exe, &new).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        std::fs::write(&new, "new").unwrap();
        swap(&exe, &new).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(old(&exe)).unwrap(), "old");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
