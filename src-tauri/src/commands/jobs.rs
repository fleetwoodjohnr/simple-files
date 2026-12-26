//! Long operations: each runs on its own thread, reports over a channel to the window that
//! started it, and asks that window about name conflicts.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use simple_files_core::ops::{self, Choice, Conflict, Control, Host, Kind, Outcome, Progress, Step};
use simple_files_core::{archive, list, paths};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, WebviewWindow};

use super::files::SystemBin;
use super::{CmdError, CmdResult};
use crate::state::{AppState, lock};

pub struct Job {
    control: Arc<Control>,
    answers: Sender<Option<(Choice, bool)>>,
    window: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Request {
    Copy {
        sources: Vec<String>,
        dest: String,
    },
    Move {
        sources: Vec<String>,
        dest: String,
    },
    Delete {
        sources: Vec<String>,
    },
    Trash {
        sources: Vec<String>,
    },
    /// `sources` are paths inside the archive; empty means everything.
    Extract {
        archive: String,
        sources: Vec<String>,
        dest: String,
    },
    Compress {
        sources: Vec<String>,
        dest: String,
    },
}

#[derive(Serialize, Clone)]
pub struct Side {
    path: String,
    dir: bool,
    size: u64,
    mtime: i64,
}

#[derive(Serialize, Clone)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    Progress(Progress),
    Conflict { from: Side, to: Side, merge: bool, mismatch: bool },
    Done { errors: Vec<(String, String)>, skipped: u64, cancelled: bool, created: Vec<String> },
}

struct Window {
    events: Channel<Event>,
    answers: Receiver<Option<(Choice, bool)>>,
    /// "Do this for all".
    always: Option<Choice>,
    sent: Instant,
    last: Progress,
}

fn side(path: &Path) -> Side {
    let found = path.file_name().and_then(|n| list::entry(path, n));
    let list::Entry(_, flags, size, mtime) = found.unwrap_or(list::Entry(String::new(), 0, 0, 0));
    Side { path: paths::encode(path), dir: flags & list::DIR != 0, size, mtime }
}

impl Host for Window {
    fn progress(&mut self, p: &Progress) {
        self.last = p.clone();
        if self.sent.elapsed() >= Duration::from_millis(100) {
            self.sent = Instant::now();
            let _ = self.events.send(Event::Progress(p.clone()));
        }
    }

    fn conflict(&mut self, c: &Conflict) -> Option<Choice> {
        if let Some(choice) = self.always
            && !(c.mismatch && choice == Choice::Replace)
        {
            return Some(choice);
        }
        self.events.send(Event::Conflict { from: side(c.from), to: side(c.to), merge: c.merge, mismatch: c.mismatch }).ok()?;
        let (choice, all) = self.answers.recv().ok()??;
        if all {
            self.always = Some(choice);
        }
        Some(choice)
    }
}

pub fn running(app: &AppHandle) -> bool {
    !lock(&app.state::<AppState>().jobs).is_empty()
}

fn stop(job: &Job) {
    job.control.cancel();
    let _ = job.answers.send(None);
}

pub fn cancel_all(app: &AppHandle) {
    lock(&app.state::<AppState>().jobs).values().for_each(stop);
}

/// A closed window cannot answer questions any more.
pub fn abandon(app: &AppHandle, window: &str) {
    lock(&app.state::<AppState>().jobs).values().filter(|j| j.window == window).for_each(stop);
}

fn same_disk(sources: &[PathBuf], dest: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(dest) = dest.metadata() else { return false };
    sources.iter().all(|s| s.symlink_metadata().is_ok_and(|m| m.dev() == dest.dev()))
}

#[tauri::command]
pub fn op_start(app: AppHandle, window: WebviewWindow, request: Request, events: Channel<Event>) -> CmdResult<u32> {
    let state = app.state::<AppState>();
    let id = state.next_job.fetch_add(1, Ordering::Relaxed);
    let control = Arc::new(Control::default());
    let (answers, received) = channel();
    let work = prepare(&request)?;
    lock(&state.jobs).insert(id, Job { control: control.clone(), answers, window: window.label().into() });
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let mut host = Window { events: events.clone(), answers: received, always: None, sent: Instant::now(), last: Progress::default() };
        let (out, step) = execute(&state, work, &mut host, &control);
        if let Some(step) = step {
            state.remember(step);
        }
        lock(&state.jobs).remove(&id);
        let _ = events.send(Event::Progress(host.last.clone()));
        let _ = events.send(Event::Done {
            errors: out.errors,
            skipped: out.skipped,
            cancelled: out.cancelled,
            created: out.created.iter().map(paths::encode).collect(),
        });
    });
    Ok(id)
}

enum Work {
    Transfer(Kind, Vec<PathBuf>, PathBuf),
    Delete(Vec<PathBuf>),
    Trash(Vec<PathBuf>),
    Extract(PathBuf, Vec<String>, PathBuf),
    Compress(Vec<PathBuf>, PathBuf),
}

fn prepare(request: &Request) -> CmdResult<Work> {
    let all = |v: &[String]| paths::decode_all(v);
    Ok(match request {
        Request::Copy { sources, dest } => Work::Transfer(Kind::Copy, all(sources)?, paths::decode(dest)?),
        Request::Move { sources, dest } => Work::Transfer(Kind::Move, all(sources)?, paths::decode(dest)?),
        Request::Delete { sources } => Work::Delete(all(sources)?),
        Request::Trash { sources } => Work::Trash(all(sources)?),
        Request::Extract { archive, sources, dest } => Work::Extract(paths::decode(archive)?, sources.clone(), paths::decode(dest)?),
        Request::Compress { sources, dest } => Work::Compress(all(sources)?, paths::decode(dest)?),
    })
}

fn failed(message: impl std::fmt::Display) -> Outcome {
    let cancelled = message.to_string() == "Cancelled";
    Outcome { errors: if cancelled { vec![] } else { vec![(String::new(), message.to_string())] }, cancelled, ..Default::default() }
}

fn execute(state: &AppState, work: Work, host: &mut Window, control: &Control) -> (Outcome, Option<Step>) {
    use ops::Bin;
    // Renames and trashing are instant and never wait behind a long copy.
    let instant = match &work {
        Work::Transfer(Kind::Move, sources, dest) => same_disk(sources, dest),
        Work::Trash(_) | Work::Delete(_) => true,
        _ => false,
    };
    let _turn = (!instant).then(|| lock(&state.lane));
    match work {
        Work::Transfer(kind, sources, dest) => match ops::transfer(kind, &sources, &dest, host, control) {
            Ok(mut out) => {
                let step = match kind {
                    Kind::Copy if !out.created.is_empty() => Some(Step::Copy { sources, dest, created: out.created.clone() }),
                    Kind::Move if !out.moved.is_empty() => {
                        out.created = out.moved.iter().map(|m| m.1.clone()).collect();
                        Some(Step::Move { sources, dest, moved: out.moved.clone(), made: out.made.clone() })
                    }
                    _ => None,
                };
                (out, step)
            }
            Err(e) => (failed(e), None),
        },
        Work::Delete(targets) => (ops::delete(&targets, host, control), None),
        Work::Trash(targets) => {
            let mut out = Outcome::default();
            let mut done = Vec::new();
            let mut progress = Progress { total_items: targets.len() as u64, ..Default::default() };
            for target in targets {
                if control.cancelled() {
                    out.cancelled = true;
                    break;
                }
                match SystemBin.put(std::slice::from_ref(&target)) {
                    Ok(()) => done.push(target.clone()),
                    Err(e) => out.errors.push((paths::encode(&target), e.0)),
                }
                progress.done_items += 1;
                progress.current = target.file_name().map(paths::encode).unwrap_or_default();
                host.progress(&progress);
            }
            let step = (!done.is_empty()).then_some(Step::Trash(done));
            (out, step)
        }
        Work::Extract(from, only, dest) => {
            let mut progress = Progress::default();
            match archive::extract(&from, &only, &dest, u64::MAX, control, &mut |n| {
                progress.done_bytes += n;
                host.progress(&progress);
            }) {
                Ok(created) => {
                    (Outcome { created: created.clone(), ..Default::default() }, Some(Step::Copy { sources: vec![], dest, created }))
                }
                Err(e) => (failed(e), None),
            }
        }
        Work::Compress(sources, to) => {
            let mut progress = Progress { total_bytes: list::totals(&sources, &Default::default()).size, ..Default::default() };
            match archive::create(&sources, &to, control, &mut |n| {
                progress.done_bytes += n;
                host.progress(&progress);
            }) {
                Ok(()) => {
                    let made = Outcome { created: vec![to.clone()], ..Default::default() };
                    (made, Some(Step::Copy { sources: vec![], dest: to.clone(), created: vec![to] }))
                }
                Err(e) => (failed(e), None),
            }
        }
    }
}

#[tauri::command]
pub fn op_answer(app: AppHandle, id: u32, choice: Option<Choice>, all: bool) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let jobs = lock(&state.jobs);
    let job = jobs.get(&id).ok_or_else(|| CmdError::invalid("That operation has ended"))?;
    let _ = job.answers.send(choice.map(|c| (c, all)));
    Ok(())
}

#[tauri::command]
pub fn op_control(app: AppHandle, id: u32, action: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    if let Some(job) = lock(&state.jobs).get(&id) {
        match action.as_str() {
            "pause" => job.control.pause(true),
            "resume" => job.control.pause(false),
            "cancel" => stop(job),
            _ => return Err(CmdError::invalid("unknown action")),
        }
    }
    Ok(())
}
