use super::*;
use std::os::unix::fs::symlink;

struct Always(Choice);
impl Host for Always {
    fn conflict(&mut self, _: &Conflict) -> Option<Choice> {
        Some(self.0)
    }
}

/// A trash that is a folder, so tests never touch the real one.
struct FolderBin(PathBuf);
impl Bin for FolderBin {
    fn put(&self, paths: &[PathBuf]) -> Result<()> {
        for p in paths {
            fs::rename(p, self.0.join(p.file_name().unwrap_or_default()))?;
        }
        Ok(())
    }
    fn restore(&self, paths: &[PathBuf]) -> Result<()> {
        for p in paths {
            rename_new(&self.0.join(p.file_name().unwrap_or_default()), p)?;
        }
        Ok(())
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}
fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn run(kind: Kind, from: &[&Path], to: &Path, choice: Choice) -> Outcome {
    let from: Vec<PathBuf> = from.iter().map(|p| p.to_path_buf()).collect();
    transfer(kind, &from, to, &mut Always(choice), &Control::default()).unwrap()
}

fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    write(&src.join("tree/a.txt"), "new a");
    write(&src.join("tree/sub/b.txt"), "new b");
    symlink("/etc/passwd", src.join("tree/link")).unwrap();
    fs::create_dir(&dst).unwrap();
    (dir, src, dst)
}

#[test]
fn copy_keeps_links_modes_and_times_and_undo_removes_only_what_was_made() {
    let (dir, src, dst) = setup();
    fs::set_permissions(src.join("tree/a.txt"), Permissions::from_mode(0o4750)).unwrap();
    let out = run(Kind::Copy, &[&src.join("tree")], &dst, Choice::Skip);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(read(&dst.join("tree/sub/b.txt")), "new b");
    assert_eq!(fs::read_link(dst.join("tree/link")).unwrap(), Path::new("/etc/passwd"));
    let copy = dst.join("tree/a.txt").metadata().unwrap();
    assert_eq!(copy.permissions().mode() & 0o7777, 0o750, "setuid is not copied");
    assert_eq!(copy.modified().unwrap(), src.join("tree/a.txt").metadata().unwrap().modified().unwrap());
    assert_eq!(out.created, [dst.join("tree")]);

    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let step = Step::Copy { sources: vec![src.join("tree")], dest: dst.clone(), created: out.created };
    step.undo(&FolderBin(bin)).unwrap();
    assert!(!dst.join("tree").exists() && src.join("tree").exists());
}

#[test]
fn conflicts_follow_the_choice() {
    let (_dir, src, dst) = setup();
    write(&dst.join("tree/a.txt"), "old a");
    write(&dst.join("tree/mine.txt"), "mine");
    let skip = run(Kind::Copy, &[&src.join("tree")], &dst, Choice::Skip);
    assert_eq!(skip.skipped, 1, "the folder itself is asked about first");

    let replaced = run(Kind::Copy, &[&src.join("tree")], &dst, Choice::Replace);
    assert_eq!(read(&dst.join("tree/a.txt")), "new a");
    assert_eq!(read(&dst.join("tree/mine.txt")), "mine", "merging keeps what was only there");
    assert!(!replaced.created.contains(&dst.join("tree/a.txt")), "undo must not remove a replaced file");

    run(Kind::Copy, &[&src.join("tree")], &dst, Choice::KeepBoth);
    assert_eq!(read(&dst.join("tree (2)/a.txt")), "new a");
    // No temporary files are left anywhere.
    assert!(!list::list(&dst.join("tree")).unwrap().iter().any(|e| e.0.starts_with(".sf-part")));
}

#[test]
fn moving_into_an_existing_folder_leaves_what_was_skipped() {
    let (_dir, src, dst) = setup();
    write(&dst.join("tree/a.txt"), "old a");
    struct MergeSkip;
    impl Host for MergeSkip {
        fn conflict(&mut self, c: &Conflict) -> Option<Choice> {
            Some(if c.merge { Choice::Replace } else { Choice::Skip })
        }
    }
    let out = transfer(Kind::Move, &[src.join("tree")], &dst, &mut MergeSkip, &Control::default()).unwrap();
    assert_eq!(out.skipped, 1);
    assert_eq!(read(&dst.join("tree/a.txt")), "old a");
    assert_eq!(read(&src.join("tree/a.txt")), "new a", "a skipped source stays");
    assert_eq!(read(&dst.join("tree/sub/b.txt")), "new b");
    assert!(!src.join("tree/sub").exists());
}

#[test]
fn move_undo_and_redo() {
    let (dir, src, dst) = setup();
    let out = run(Kind::Move, &[&src.join("tree")], &dst, Choice::Skip);
    assert!(!src.join("tree").exists());
    let bin = FolderBin(dir.path().into());
    let step = Step::Move { sources: vec![src.join("tree")], dest: dst.clone(), moved: out.moved, made: out.made };
    step.undo(&bin).unwrap();
    assert!(src.join("tree/sub/b.txt").exists() && !dst.join("tree").exists());
    step.redo(&bin).unwrap();
    assert!(dst.join("tree/sub/b.txt").exists());
}

/// Tmpfs and the disk are different devices on most Linux systems; skipped where they are not.
#[test]
fn moving_across_devices_copies_then_removes() {
    let (dir, src, _) = setup();
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else { return };
    if same_device(&src, other.path()) {
        return;
    }
    let out = run(Kind::Move, &[&src.join("tree")], other.path(), Choice::Skip);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert!(!src.join("tree").exists());
    assert_eq!(read(&other.path().join("tree/sub/b.txt")), "new b");
    let step = Step::Move { sources: vec![src.join("tree")], dest: other.path().into(), moved: out.moved, made: out.made };
    step.undo(&FolderBin(dir.path().into())).unwrap();
    assert_eq!(read(&src.join("tree/sub/b.txt")), "new b");
    assert!(!other.path().join("tree").exists());
}

#[test]
fn a_folder_cannot_go_inside_itself_even_through_a_link() {
    let (dir, src, _) = setup();
    let inside = src.join("tree/sub");
    let through = dir.path().join("shortcut");
    symlink(&inside, &through).unwrap();
    for dest in [&inside, &through, &src.join("tree")] {
        assert!(transfer(Kind::Copy, &[src.join("tree")], dest, &mut Quiet, &Control::default()).is_err());
    }
}

#[test]
fn pasting_beside_the_original_makes_a_second_copy() {
    let (_dir, src, _) = setup();
    run(Kind::Copy, &[&src.join("tree/a.txt")], &src.join("tree"), Choice::Replace);
    assert_eq!(read(&src.join("tree/a (2).txt")), "new a");
    let out = run(Kind::Move, &[&src.join("tree/a.txt")], &src.join("tree"), Choice::Replace);
    assert!(out.moved.is_empty());
}

#[test]
fn cancelling_mid_copy_leaves_no_partial_file() {
    let (_dir, src, dst) = setup();
    fs::write(src.join("big"), vec![7u8; 20 << 20]).unwrap();
    struct Stop<'a>(&'a Control);
    impl Host for Stop<'_> {
        fn progress(&mut self, _: &Progress) {
            self.0.cancel();
        }
        fn conflict(&mut self, _: &Conflict) -> Option<Choice> {
            None
        }
    }
    let control = Control::default();
    let out = transfer(Kind::Move, &[src.join("big")], &dst, &mut Stop(&control), &control).unwrap();
    // Same disk: a move is a rename and finishes at once. Copy shows the interrupted case.
    assert!(!out.cancelled);
    let control = Control::default();
    let out = transfer(Kind::Copy, &[dst.join("big")], &src, &mut Stop(&control), &control).unwrap();
    assert!(out.cancelled);
    assert_eq!(fs::read_dir(&src).unwrap().count(), 1, "only the untouched tree is left");
}

#[test]
fn delete_removes_links_not_their_targets() {
    let (dir, src, _) = setup();
    write(&dir.path().join("keep/important"), "x");
    symlink(dir.path().join("keep"), src.join("tree/to-keep")).unwrap();
    let out = delete(&[src.join("tree")], &mut Quiet, &Control::default());
    assert!(out.errors.is_empty());
    assert!(!src.join("tree").exists() && dir.path().join("keep/important").exists());
}

#[test]
fn rename_swaps_names_and_is_all_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (dir.path().join("a"), dir.path().join("b"), dir.path().join("c"));
    write(&a, "A");
    write(&b, "B");
    write(&c, "C");
    let pairs = rename(&[(a.clone(), "b".into()), (b.clone(), "a".into())]).unwrap();
    assert_eq!((read(&a), read(&b)), ("B".into(), "A".into()));
    Step::Rename(pairs).undo(&FolderBin(dir.path().into())).unwrap();
    assert_eq!((read(&a), read(&b)), ("A".into(), "B".into()));
    assert!(rename(&[(a.clone(), "x".into()), (b.clone(), "c".into())]).is_err(), "c is taken");
    assert_eq!((read(&a), read(&b), read(&c)), ("A".into(), "B".into(), "C".into()));
    assert!(!dir.path().join("x").exists());
    assert!(rename(&[(a, "../out".into())]).is_err());
}

/// Someone else with write access swaps a folder for a link to yours as soon as the first file in
/// it is gone. Both files it holds have the same names as yours.
struct Swap {
    folder: PathBuf,
    aside: PathBuf,
    yours: PathBuf,
}
impl Host for Swap {
    fn progress(&mut self, _: &Progress) {
        let left = fs::read_dir(&self.folder).map_or(0, Iterator::count);
        if left == 1 && !self.aside.exists() {
            fs::rename(&self.folder, &self.aside).unwrap();
            symlink(&self.yours, &self.folder).unwrap();
        }
    }
    fn conflict(&mut self, _: &Conflict) -> Option<Choice> {
        None
    }
}

fn swap(dir: &Path) -> Swap {
    for name in ["one", "two"] {
        write(&dir.join("shared/tree/sub").join(name), "theirs");
        write(&dir.join("yours").join(name), "yours");
    }
    Swap { folder: dir.join("shared/tree/sub"), aside: dir.join("aside"), yours: dir.join("yours") }
}

#[test]
fn delete_is_not_redirected_by_a_folder_swapped_for_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = swap(dir.path());
    delete(&[dir.path().join("shared/tree")], &mut host, &Control::default());
    assert!(host.aside.exists(), "the swap happened");
    assert_eq!(fs::read_dir(dir.path().join("yours")).unwrap().count(), 2);
}

#[test]
fn moving_to_another_disk_is_not_redirected_either() {
    let dir = tempfile::tempdir().unwrap();
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else { return };
    if same_device(dir.path(), other.path()) {
        return;
    }
    let mut host = swap(dir.path());
    transfer(Kind::Move, &[dir.path().join("shared/tree")], other.path(), &mut host, &Control::default()).unwrap();
    assert!(host.aside.exists(), "the swap happened");
    assert_eq!(fs::read_dir(dir.path().join("yours")).unwrap().count(), 2);
}
