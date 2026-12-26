//! Updates from GitHub releases. The signed release information is checked first
//! (`simple_files_core::update`); only then is the file downloaded, and it must carry its own
//! signature and match the listed hash. An AppImage replaces itself at once and runs the new
//! version on the next start; deb and rpm wait for the person, because installing needs their
//! password; other installs are only told.

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use simple_files_core::update::{self, ReleaseMeta};
use tauri::utils::config::BundleType;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::UpdaterExt;

use super::{CmdError, CmdResult, blocking};
use crate::state::{AppState, lock};

/// This copy's version. The update rehearsal builds the same source as two different versions.
pub const VERSION: &str = match option_env!("SIMPLE_FILES_REHEARSAL_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// The rehearsal builds with its own server and throwaway key. A release build with any of those
/// overrides set does not compile.
#[cfg(not(debug_assertions))]
const _: () = assert!(
    option_env!("SIMPLE_FILES_UPDATE_BASE").is_none()
        && option_env!("SIMPLE_FILES_UPDATE_KEY").is_none()
        && option_env!("SIMPLE_FILES_REHEARSAL_VERSION").is_none(),
    "update rehearsal overrides must not be set in a release build"
);

#[derive(Debug, Clone, Serialize, Default)]
pub struct Status {
    version: Option<String>,
    /// `none`, `restart` (installed), `install` (needs the password) or `notify`.
    state: &'static str,
    note: Option<String>,
}

/// A downloaded package waiting for the person, and what was last announced.
#[derive(Default)]
pub struct Updates {
    package: Option<Vec<u8>>,
    status: Status,
}

static UPDATES: Mutex<Updates> = Mutex::new(Updates { package: None, status: Status { version: None, state: "", note: None } });

fn base() -> String {
    option_env!("SIMPLE_FILES_UPDATE_BASE").map_or_else(update::feed, str::to_string)
}

fn keys() -> Vec<&'static str> {
    match option_env!("SIMPLE_FILES_UPDATE_KEY") {
        Some(key) => vec![key],
        None => update::KEYS.to_vec(),
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn get(url: &str, limit: u64) -> CmdResult<Vec<u8>> {
    // Plain HTTP is accepted only for the update rehearsal's local server.
    let local = option_env!("SIMPLE_FILES_UPDATE_BASE").is_some() && url.starts_with("http://127.0.0.1:");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .https_only(!local)
        .user_agent("simple-files")
        .build()
        .into();
    let failed = |e: ureq::Error| CmdError::new("network", format!("Couldn't check for updates ({e})"));
    agent.get(url).call().map_err(failed)?.body_mut().with_config().limit(limit).read_to_vec().map_err(failed)
}

/// Not the updater plugin's own `rpm -U`: rpm refuses unsigned packages where signatures are
/// required (Fedora), and the download's own signature has been checked by then. Programs are
/// looked for only in system folders, never on the person's PATH, since they run as root.
fn package_command(kind: &BundleType, find: impl Fn(&str) -> Option<PathBuf>) -> Option<(PathBuf, PathBuf, &'static [&'static str])> {
    let commands: &[(&str, &'static [&'static str])] = match kind {
        BundleType::Rpm => &[
            ("dnf", &["install", "--nogpgcheck", "-y"]),
            ("zypper", &["--non-interactive", "install", "--allow-unsigned-rpm", "-f"]),
            ("yum", &["install", "--nogpgcheck", "-y"]),
        ],
        BundleType::Deb => &[("apt-get", &["install", "-y"])],
        _ => return None,
    };
    let pkexec = find("pkexec")?;
    commands.iter().find_map(|(program, args)| Some((pkexec.clone(), find(program)?, *args)))
}

fn system_program(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|dir| Path::new(dir).join(name)).find(|p| p.is_file())
}

enum Way {
    Replace,
    Package,
    Tell,
}

fn way() -> Way {
    if std::env::var_os("FLATPAK_ID").is_some() {
        return Way::Tell;
    }
    match tauri::utils::platform::bundle_type() {
        Some(BundleType::AppImage) => Way::Replace,
        Some(ref kind @ (BundleType::Deb | BundleType::Rpm)) if package_command(kind, system_program).is_some() => Way::Package,
        _ => Way::Tell,
    }
}

fn failed(what: &'static str) -> impl Fn(tauri_plugin_updater::Error) -> CmdError {
    move |e| CmdError::new("update", format!("{what} ({e})"))
}

async fn check(app: &AppHandle) -> CmdResult<Status> {
    let state = app.state::<AppState>();
    let seen = state.config().update_seen;
    let (meta, signer): (ReleaseMeta, usize) = blocking(|| {
        let meta = get(&format!("{}/release-meta.json", base()), 64 << 10)?;
        let signature = get(&format!("{}/release-meta.json.sig", base()), 4 << 10)?;
        Ok(update::verify(&meta, &String::from_utf8_lossy(&signature), &keys())?)
    })
    .await?;
    let offer = update::evaluate(&meta, VERSION, seen, now())?;
    state.update_config(|c| (c.update_checked, c.update_seen) = (now(), meta.issued))?;

    let mut status = Status { version: offer.version, state: "none", note: offer.blocked.map(Into::into) };
    if status.version.is_none() {
        return Ok(status);
    }
    status.state = "notify";
    if status.note.is_some() || matches!(way(), Way::Tell) {
        return Ok(status);
    }
    let offline = "Couldn't read the update feed";
    let endpoint = format!("{}/latest.json", base()).parse().map_err(|_| CmdError::invalid("bad update address"))?;
    let found = app
        .updater_builder()
        .pubkey(keys()[signer].trim())
        .endpoints(vec![endpoint])
        .map_err(failed(offline))?
        .build()
        .map_err(failed(offline))?
        .check()
        .await
        .map_err(failed(offline))?;
    // The feed must announce exactly what the signed information names.
    let Some(found) = found.filter(|f| f.version == meta.version) else {
        status.note = Some("The update feed does not match the signed release information. Try again later.".into());
        return Ok(status);
    };
    // Nothing is returned unless the download's own signature checks out.
    let bytes = found
        .download(|_, _| {}, || {})
        .await
        .map_err(failed("The update could not be downloaded or is not signed by Simple Files. Nothing was changed"))?;
    let name = found.download_url.path_segments().and_then(Iterator::last).unwrap_or_default().to_string();
    update::check_artifact(&meta, &name, &bytes)?;
    if matches!(way(), Way::Replace) {
        blocking(move || found.install(bytes).map_err(failed("The update could not be installed. Nothing was changed"))).await?;
        status.state = "restart";
    } else {
        lock(&UPDATES).package = Some(bytes);
        status.state = "install";
    }
    Ok(status)
}

/// With `automatic`, only if the setting allows it and a day has passed; what was already found
/// is reported again without asking the network.
#[tauri::command]
pub async fn update_check(app: AppHandle, automatic: bool) -> CmdResult<Option<Status>> {
    let known = lock(&UPDATES).status.clone();
    if matches!(known.state, "restart" | "install") {
        return Ok(Some(known));
    }
    let config = app.state::<AppState>().config();
    if automatic && (!config.updates || now() - config.update_checked < 86_400) {
        return Ok(None);
    }
    let status = check(&app).await?;
    lock(&UPDATES).status = status.clone();
    Ok(Some(status))
}

/// Run by root's shell with a file name, a checksum and the package manager's command. The package
/// comes through a pipe and is saved where only root can write: in a folder of the person's, any
/// program of theirs could swap it while the password is asked for.
const INSTALL: &str = r#"set -e
umask 022
folder=$(mktemp -d /var/tmp/simple-files.XXXXXXXX)
trap 'rm -rf "$folder"' EXIT
file="$folder/$1"
sum=$2
shift 2
cat >"$file"
echo "$sum  $file" | sha256sum --check --status
"$@" "$file""#;

/// `command` is what runs `INSTALL`; `installer` is the package manager and its arguments.
fn install_with(mut command: Command, name: &str, installer: &[&OsStr], bytes: &[u8]) -> std::io::Result<Option<i32>> {
    command.args(["-c", INSTALL, "sh", name, &update::sha256(bytes)]).args(installer);
    let mut child = command.stdin(Stdio::piped()).spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        // Fails if no password is given; the exit code tells.
        let _ = pipe.write_all(bytes);
    }
    Ok(child.wait()?.code())
}

fn install_package(bytes: &[u8]) -> CmdResult<()> {
    let kind = tauri::utils::platform::bundle_type().ok_or_else(|| CmdError::invalid("Not installed from a package"))?;
    let (pkexec, program, args) =
        package_command(&kind, system_program).ok_or_else(|| CmdError::invalid("Update Simple Files with your package manager"))?;
    let mut command = Command::new(pkexec);
    command.arg("/bin/sh");
    let name = if matches!(kind, BundleType::Rpm) { "update.rpm" } else { "update.deb" };
    let installer: Vec<&OsStr> = std::iter::once(program.as_os_str()).chain(args.iter().map(OsStr::new)).collect();
    match install_with(command, name, &installer, bytes)? {
        Some(0) => Ok(()),
        Some(126 | 127) => Err(CmdError::new("update", "The update was not installed: your password was not given. Nothing was changed")),
        code => Err(CmdError::new("update", format!("The package manager could not install the update ({code:?}). Nothing was changed"))),
    }
}

/// Installs what was downloaded, if it still needs installing, and restarts.
#[tauri::command]
pub async fn update_apply(app: AppHandle) -> CmdResult<()> {
    if super::jobs::running(&app) {
        return Err(CmdError::invalid("Wait for the file operations to finish first"));
    }
    let (state, package) = {
        let updates = lock(&UPDATES);
        (updates.status.state, updates.package.clone())
    };
    match (state, package) {
        ("restart", _) => {}
        ("install", Some(bytes)) => blocking(move || install_package(&bytes)).await?,
        _ => return Err(CmdError::invalid("There is no update to install")),
    }
    app.restart()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_installed_by_the_package_manager_found_in_system_folders() {
        let only = |names: &'static [&'static str]| move |name: &str| names.contains(&name).then(|| PathBuf::from("/usr/bin").join(name));
        let (pkexec, program, args) = package_command(&BundleType::Rpm, only(&["pkexec", "zypper", "dnf"])).expect("dnf");
        assert_eq!((pkexec, program, args), ("/usr/bin/pkexec".into(), "/usr/bin/dnf".into(), &["install", "--nogpgcheck", "-y"][..]));
        assert_eq!(package_command(&BundleType::Deb, only(&["pkexec", "apt-get"])).map(|c| c.2), Some(&["install", "-y"][..]));
        // An Arch package made from the deb has no apt-get; without pkexec nothing can ask for the password.
        assert!(package_command(&BundleType::Deb, only(&["pkexec", "pacman"])).is_none());
        assert!(package_command(&BundleType::Rpm, only(&["dnf"])).is_none());
        assert!(package_command(&BundleType::AppImage, only(&["pkexec", "dnf"])).is_none());
    }

    #[test]
    fn the_package_is_installed_from_a_private_copy_of_what_was_checked() {
        let dir = std::env::temp_dir().join(format!("sf-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Stands for the package manager: notes what it was given and where, then fails.
        let script = r#"cp "$2" "$1/got"; stat -c %a "$(dirname "$2")" "$2" >"$1/modes"; echo "$2" >"$1/file"; exit 7"#;
        let installer = ["/bin/sh", "-c", script, "sh"].map(OsStr::new);
        let installer = [&installer[..], &[dir.as_os_str()]].concat();
        // Longer than a pipe holds.
        let bytes: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        assert_eq!(install_with(Command::new("/bin/sh"), "update.rpm", &installer, &bytes).unwrap(), Some(7));
        assert_eq!(std::fs::read(dir.join("got")).unwrap(), bytes);
        // Only the folder is private: what the package manager writes elsewhere is for everyone.
        assert_eq!(std::fs::read_to_string(dir.join("modes")).unwrap(), "700\n644\n");
        let file = std::fs::read_to_string(dir.join("file")).unwrap();
        assert!(file.trim_end().ends_with("/update.rpm") && !Path::new(file.trim_end()).exists(), "{file}");

        // Cut short on the way: nothing is installed.
        std::fs::remove_file(dir.join("got")).unwrap();
        let mut cut = Command::new("/bin/sh");
        cut.args(["-c", INSTALL, "sh", "update.rpm", &update::sha256(&bytes)]).args(&installer).stdin(Stdio::null());
        assert_ne!(cut.status().unwrap().code(), Some(7));
        assert!(!dir.join("got").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
