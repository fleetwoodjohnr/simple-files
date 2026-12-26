//! Programs of the system that read files for us (ffmpeg, poppler, LibreOffice, bsdtar). The files
//! may be hostile and the programs may have holes, so they run shut in by bubblewrap where the
//! system has it: no network, none of your other files, and only a scratch folder to write to.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::{Error, Result};

/// A helper program from the system's own folders, never from the user's PATH.
pub fn tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/local/bin", "/app/bin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file())
}

fn shut_in(bwrap: &Path) -> Command {
    let mut command = Command::new(bwrap);
    command.env_clear().env("PATH", "/usr/bin:/bin").env("HOME", "/tmp").env("LANG", "C.UTF-8");
    command.args(["--unshare-all", "--die-with-parent", "--new-session", "--ro-bind", "/usr", "/usr"]);
    // Programs, libraries, fonts and their settings; nothing that is yours.
    for path in [
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/etc/alternatives",
        "/etc/fonts",
        "/etc/ld.so.cache",
        "/etc/libreoffice",
        "/var/cache/fontconfig",
        "/var/lib/libreoffice",
    ] {
        command.args(["--ro-bind-try", path, path]);
    }
    command.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    command
}

/// bubblewrap, if it works here: some systems and containers don't let ordinary users make one.
fn bwrap() -> Option<&'static Path> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let bwrap = tool("bwrap")?;
            let mut trial = shut_in(&bwrap);
            trial.args(["--", "/usr/bin/true"]);
            wait(trial, within(Duration::from_secs(5))).ok()?.then_some(bwrap)
        })
        .as_deref()
}

pub fn can_confine() -> bool {
    bwrap().is_some()
}

/// `program`, able to read `input` and write to `work` and shut off from everything else. Without
/// bubblewrap it runs as an ordinary program: see `can_confine`.
pub fn confined(program: &Path, input: &Path, work: Option<&Path>) -> Command {
    let Some(bwrap) = bwrap() else {
        let mut command = Command::new(program);
        crate::env::clean(&mut command);
        return command;
    };
    let mut command = shut_in(bwrap);
    if let Some(work) = work {
        command.arg("--bind").arg(work).arg(work);
    }
    // After `work`, which may hold the input: that stays read-only.
    command.arg("--ro-bind").arg(input).arg(input).arg("--").arg(program);
    command
}

/// For `wait`: gives up after `limit`.
pub fn within(limit: Duration) -> impl FnMut() -> Result<()> {
    let end = Instant::now() + limit;
    move || if Instant::now() > end { Err(Error::new("The program that reads this file took too long")) } else { Ok(()) }
}

fn watch(mut child: Child, mut check: impl FnMut() -> Result<()>) -> Result<bool> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if let Err(e) = check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Runs to the end, or until `check` fails; then it is killed. True if it succeeded.
pub fn wait(mut command: Command, check: impl FnMut() -> Result<()>) -> Result<bool> {
    watch(command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?, check)
}

/// The first `most` bytes a program prints, and whether it succeeded.
pub fn output(mut command: Command, most: u64, limit: Duration) -> Result<(Vec<u8>, bool)> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let printed = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        // Closing the pipe at `most` ends the program too.
        printed.map_or(Ok(0), |p| p.take(most).read_to_end(&mut out)).map(|_| out)
    });
    let ended_well = watch(child, within(limit))?;
    let out = reader.join().map_err(|_| Error::new("The program that reads this file failed"))??;
    Ok((out, ended_well))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(input: &Path, work: Option<&Path>, script: &str) -> (String, bool) {
        let mut command = confined(Path::new("/bin/sh"), input, work);
        command.args(["-c", script]);
        let (out, ok) = output(command, 1000, Duration::from_secs(10)).unwrap();
        (String::from_utf8(out).unwrap(), ok)
    }

    #[test]
    fn a_confined_program_sees_only_its_file_and_scratch_folder() {
        if !can_confine() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (input, secret, work) = (dir.path().join("in put"), dir.path().join("secret"), dir.path().join("work"));
        std::fs::write(&input, "hello").unwrap();
        std::fs::write(&secret, "secret").unwrap();
        std::fs::create_dir(&work).unwrap();
        assert_eq!(sh(&input, None, &format!("cat '{}'", input.display())), ("hello".into(), true));
        assert!(!sh(&input, None, &format!("cat '{}'", secret.display())).1);
        assert!(!sh(&input, Some(&work), &format!("echo x > '{}'", input.display())).1, "the file is read-only");
        assert!(sh(&input, Some(&work), &format!("echo x > '{}/out'", work.display())).1);
        assert!(work.join("out").is_file());
        // No network: a server on this computer cannot be reached either.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let _ = sh(&input, None, &format!("exec bash -c 'exec 3<>/dev/tcp/127.0.0.1/{port}'"));
        assert!(server.accept().is_err());
    }

    #[test]
    fn programs_are_stopped_when_they_take_or_print_too_much() {
        let start = Instant::now();
        let mut command = Command::new("sleep");
        command.arg("20");
        assert!(wait(command, within(Duration::from_millis(100))).is_err());
        assert_eq!(output(Command::new("yes"), 10, Duration::from_secs(10)).unwrap().0.len(), 10);
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
