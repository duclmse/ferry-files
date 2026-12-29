//! What git says changed in the repositories of the computer's folders. Read only.
//!
//! A repository's own settings can name programs for git to run: a file monitor, filters that
//! read files, a transport to fetch with. A folder someone else made must not start them by
//! being looked at, so they're turned off here; where that can't be done safely there's no
//! status.
//!
//! After rustyfiles (`rf-win/src/git.rs`), MIT, Copyright (c) 2026 Özer Güzel (gelenmedya): the
//! notice is in ferry-logic's `licenses/rustyfiles-LICENSE.txt`.

use crate::platform;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, mpsc};
use std::time::{Duration, SystemTime};

pub use ferry_logic::git::{State, Status};

/// A repository that takes longer isn't asked again in this run.
const LONGEST: Duration = Duration::from_secs(30);

/// The git to run; None: there isn't one.
fn program() -> Option<PathBuf> {
    static GIT: LazyLock<Option<PathBuf>> =
        LazyLock::new(|| platform::real_program(crate::code::find("git")?));
    GIT.clone()
}

/// The top folder of the repository the computer's folder `dir` is in (both app paths). None
/// inside a `.git` folder, whose files git says nothing of.
pub fn repo_of(dir: &str) -> Option<String> {
    if crate::inside::is_inside(dir) || dir.split('/').any(|n| n == ".git") {
        return None;
    }
    let native = platform::native(dir);
    let top = native.ancestors().find(|a| a.join(".git").exists())?;
    Some(platform::app_path(top))
}

/// The state of the item at `path` in the repository at `root`.
pub fn state_in(root: &str, st: &Status, path: &str) -> Option<State> {
    st.of(inside(root, path)?)
}

/// Whether `state_in` says of the folder at `path` what's in it, not what it is itself.
pub fn state_within(root: &str, st: &Status, path: &str) -> bool {
    inside(root, path).is_some_and(|p| st.within(p))
}

/// `path` from `root`, when it's in it.
fn inside<'a>(root: &str, path: &'a str) -> Option<&'a str> {
    let rest = path.strip_prefix(root.trim_end_matches('/'))?;
    rest.strip_prefix('/').filter(|r| !r.is_empty())
}

/// When git last changed what it keeps of the repository: another stamp, and something was
/// staged, committed or checked out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stamp([Option<SystemTime>; 3]);

pub fn stamp(root: &str) -> Stamp {
    let top = platform::native(root);
    let mut dir = top.join(".git");
    // A worktree's or submodule's is a file that says where the folder is.
    if dir.is_file()
        && let Ok(text) = std::fs::read_to_string(&dir)
        && let Some(to) = text.trim().strip_prefix("gitdir: ")
    {
        dir = top.join(to);
    }
    let at = |f: &str| std::fs::metadata(dir.join(f)).ok()?.modified().ok();
    Stamp([at("index"), at("HEAD"), at("logs/HEAD")])
}

/// The changes in the repository at `root`, its top folder. Waits for git: not for the UI
/// thread. One run at a time for each repository; None when there's nothing to say (no git, not
/// a repository it reads, settings that can't be made safe).
pub fn status(root: &str) -> Option<Status> {
    static RUNS: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);
    static SLOW: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
    let git = program()?;
    let one = {
        let mut runs = RUNS.lock().unwrap_or_else(PoisonError::into_inner);
        runs.entry(root.into()).or_default().clone()
    };
    let _alone = one.lock().unwrap_or_else(PoisonError::into_inner);
    let slow = || SLOW.lock().unwrap_or_else(PoisonError::into_inner);
    if slow().contains(root) {
        return None;
    }
    match read(&git, &platform::native(root)) {
        Ok(st) => Some(st),
        Err(Failed::Slow) => {
            slow().insert(root.into());
            None
        }
        Err(Failed::No) => None,
    }
}

#[derive(Debug, PartialEq)]
enum Failed {
    /// It didn't end in time.
    Slow,
    No,
}

fn read(git: &Path, root: &Path) -> Result<Status, Failed> {
    let own = own_settings(git, root)?;
    let mut c = base(git, root);
    c.args(own.args).args([
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=normal",
        // An ignored folder by itself, without a walk of all that's in it.
        "--ignored=matching",
        // A submodule's files would be read by a git with the submodule's settings.
        "--ignore-submodules=dirty",
    ]);
    if own.partial {
        // Telling a file renamed and changed needs contents a partial clone may not have.
        c.arg("--find-renames=100%");
    }
    Ok(Status::parse(&output(c)?))
}

/// git in `root`, without the programs a repository's settings may name, but for its filters
/// (`own_settings`).
fn base(git: &Path, root: &Path) -> Command {
    let mut c = platform::command(git);
    c.arg("--no-optional-locks");
    for s in [
        "core.fsmonitor=false",
        "core.untrackedCache=false",
        "status.submoduleSummary=false",
        "submodule.recurse=false",
        "diff.ignoreSubmodules=all",
        "protocol.allow=never",
        "protocol.file.allow=never",
        "protocol.ssh.allow=never",
        "protocol.git.allow=never",
        "protocol.http.allow=never",
        "protocol.https.allow=never",
        "protocol.ext.allow=never",
    ] {
        c.args(["-c", s]);
    }
    c.current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none");
    // A `.git` that isn't a repository: not the one above it, whose paths would be others.
    if let Some(up) = root.parent() {
        c.env("GIT_CEILING_DIRECTORIES", up);
    }
    // They'd make it another repository, or `git config` list another file.
    for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_CONFIG"] {
        c.env_remove(v);
    }
    c
}

/// What git prints, if it ends well and in time.
fn output(mut c: Command) -> Result<Vec<u8>, Failed> {
    let mut child = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Failed::No)?;
    let mut from = child.stdout.take().ok_or(Failed::No)?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = vec![];
        let _ = tx.send(from.read_to_end(&mut out).map(|_| out));
    });
    let got = rx.recv_timeout(LONGEST);
    if got.is_err() {
        let _ = child.kill();
    }
    let ended = child.wait();
    match got {
        Ok(Ok(out)) if ended.is_ok_and(|s| s.success()) => Ok(out),
        Err(_) => Err(Failed::Slow),
        _ => Err(Failed::No),
    }
}

/// What a repository's own settings need before git may look at its files.
#[derive(Debug, Default, PartialEq)]
struct Own {
    /// `-c` arguments that turn its filters off.
    args: Vec<String>,
    /// A partial clone: contents can be missing, and git would fetch them.
    partial: bool,
}

fn own_settings(git: &Path, root: &Path) -> Result<Own, Failed> {
    let list = |scope: &[&str]| {
        let mut c = base(git, root);
        c.args(["config", "--list", "-z", "--name-only"])
            .args(scope);
        output(c)
    };
    match list(&["--show-scope"]) {
        Ok(out) => own_from(&out, true),
        Err(Failed::Slow) => Err(Failed::Slow),
        // git before 2.26 doesn't say whose a setting is.
        Err(Failed::No) => own_from(&list(&[])?, false),
    }
}

/// Reads git's own list of the settings in effect, which knows every spelling, included files
/// and worktrees. The filters the repository defines are turned off; the user's own (Git LFS)
/// stay. Without scopes, all are taken for the repository's. Fails on a filter whose name can't
/// be put on a command line safely.
fn own_from(listing: &[u8], scoped: bool) -> Result<Own, Failed> {
    let mut fields: Vec<&[u8]> = listing.split(|&b| b == 0).collect();
    // After the last NUL.
    fields.pop();
    let entries: Vec<(bool, &[u8])> = if scoped {
        let (pairs, []) = fields.as_chunks::<2>() else {
            return Err(Failed::No);
        };
        let own = |scope: &[u8]| !matches!(scope, b"system" | b"global" | b"command");
        pairs.iter().map(|e| (own(e[0]), e[1])).collect()
    } else {
        fields.into_iter().map(|k| (true, k)).collect()
    };
    let starts = |key: &[u8], with: &str| {
        key.get(..with.len())
            .is_some_and(|k| k.eq_ignore_ascii_case(with.as_bytes()))
    };
    let ends = |key: &[u8], with: &str| {
        key.len()
            .checked_sub(with.len())
            .is_some_and(|at| key[at..].eq_ignore_ascii_case(with.as_bytes()))
    };
    // Git LFS runs its extensions' programs, so a repository naming one has the user's own
    // filter run it.
    let every = entries
        .iter()
        .any(|&(own, key)| own && starts(key, "lfs.extension."));
    let mut names = BTreeSet::new();
    let mut partial = false;
    for (own, key) in entries {
        partial |= ends(key, ".promisor")
            || ends(key, ".partialclonefilter")
            || ends(key, "extensions.partialclone");
        if !(own || every) || !starts(key, "filter.") {
            continue;
        }
        // filter.<name>.<setting>; the name may be empty, and `* filter=` uses that one.
        let rest = &key["filter.".len()..];
        let Some(dot) = rest.iter().rposition(|&b| b == b'.') else {
            continue;
        };
        let name = &rest[..dot];
        // `-c` ends the key at the first "=", and other signs may not reach git as they are.
        if !name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_. ".contains(b))
        {
            return Err(Failed::No);
        }
        names.insert(String::from_utf8_lossy(name).into_owned());
    }
    let mut args = vec![];
    for name in names {
        for setting in ["clean=", "smudge=", "process=", "required=false"] {
            args.extend(["-c".to_string(), format!("filter.{name}.{setting}")]);
        }
    }
    Ok(Own { args, partial })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Plain git, as someone whose settings aren't the computer's.
    fn git(dir: &Path, args: &[&str]) -> Option<String> {
        let out = platform::command(program()?)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=none"])
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// A repository made to run a program, which leaves a marker, when git looks at it.
    struct Evil {
        tmp: PathBuf,
        repo: PathBuf,
    }

    impl Drop for Evil {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.tmp);
        }
    }

    impl Evil {
        /// None without git. f.txt is committed, then changed to as many bytes, so git has to
        /// compare what's in it.
        fn new(tag: &str) -> Option<Evil> {
            program()?;
            let tmp = std::env::temp_dir().join(format!("ferry-git-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&tmp);
            let repo = tmp.join("repo");
            fs::create_dir_all(&repo).unwrap();
            Self::fill(&repo);
            Some(Evil { tmp, repo })
        }

        fn fill(repo: &Path) {
            git(repo, &["init", "-q"]).unwrap();
            fs::write(repo.join("f.txt"), "a\n").unwrap();
            git(repo, &["add", "f.txt"]).unwrap();
            git(repo, &["commit", "-q", "-m", "x"]).unwrap();
            fs::write(repo.join("f.txt"), "b\n").unwrap();
        }

        fn program(&self) -> String {
            let marker = self.tmp.join("ran").display().to_string();
            format!("echo x > '{}'; :", marker.replace('\\', "/"))
        }

        fn clean(&self) -> String {
            format!("clean = \"{}\"\n", self.program())
        }

        fn append(&self, file: &str, text: &str) {
            let path = self.repo.join(file);
            let old = fs::read_to_string(&path).unwrap_or_default();
            fs::write(path, old + text).unwrap();
        }

        /// Whether the program ran since the last call.
        fn ran(&self) -> bool {
            fs::remove_file(self.tmp.join("ran")).is_ok()
        }

        /// Plain git runs the program in `dir`, or the test shows nothing; ours must not.
        #[track_caller]
        fn check(&self, dir: &Path) -> Option<Status> {
            self.ran();
            git(dir, &["--no-optional-locks", "status", "--porcelain=v2"]);
            assert!(self.ran(), "plain git doesn't run it: the test is wrong");
            let st = status(&platform::app_path(dir));
            assert!(!self.ran(), "a program from the repository's settings ran");
            st
        }

        #[track_caller]
        fn check_filter(tag: &str, section: &str, attr: &str) -> Option<Option<Status>> {
            let e = Evil::new(tag)?;
            e.append(".git/config", &format!("{section} {}", e.clean()));
            e.append(".gitattributes", &format!("* filter={attr}\n"));
            Some(e.check(&e.repo))
        }
    }

    #[test]
    fn no_file_monitor_runs() {
        let Some(e) = Evil::new("monitor") else {
            return;
        };
        e.append(
            ".git/config",
            &format!("[core]\nfsmonitor = \"{}\"\n", e.program()),
        );
        let st = e.check(&e.repo).unwrap();
        assert_eq!(st.of("f.txt"), Some(State::Modified));
    }

    #[test]
    fn no_filter_runs_however_its_section_is_spelled() {
        for (i, (section, attr)) in [
            ("[filter \"ev\"]\n", "ev"),
            ("[filter \"ev\"]", "ev"),
            ("[FILTER   \"ev\"] # c\n", "ev"),
            ("[filter.EV]\n", "ev"),
            ("[core] x = 1\n[filter \"ev\"]\n", "ev"),
            ("[filter \"e\\v\"]\n", "ev"),
            ("[filter \"a.b-c_d\"]\n", "a.b-c_d"),
            ("[filter \"\"]\n", ""),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(st) = Evil::check_filter(&format!("spelling{i}"), section, attr) else {
                return;
            };
            assert_eq!(st.unwrap().of("f.txt"), Some(State::Modified), "{section}");
        }
    }

    #[test]
    fn a_filter_that_cant_be_turned_off_means_no_status() {
        for (i, (section, attr)) in [
            ("[filter \"a=b\"]\n", "a=b"),
            ("[filter \"a\\\"b\"]\n", "a\"b"),
            ("[filter \"a$b\"]\n", "a$b"),
            ("[filter \"süz\"]\n", "süz"),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(st) = Evil::check_filter(&format!("name{i}"), section, attr) else {
                return;
            };
            assert_eq!(st, None, "{section}");
        }
    }

    #[test]
    fn no_process_filter_runs() {
        let Some(e) = Evil::new("process") else {
            return;
        };
        e.append(
            ".git/config",
            &format!(
                "[Filter \"ev\"]\nrequired = true\nprocess = \"{}\"\n",
                e.program()
            ),
        );
        e.append(".gitattributes", "* filter=ev\n");
        assert!(e.check(&e.repo).is_some());
    }

    #[test]
    fn no_filter_of_an_included_file_runs() {
        for (i, (include, more)) in [
            ("[include]", ""),
            ("[includeIf \"gitdir:**\"]", ""),
            (
                "[includeIf \"hasconfig:remote.*.url:https://e/**\"]",
                "[remote \"o\"]\nurl = https://e/x\n",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(e) = Evil::new(&format!("include{i}")) else {
                return;
            };
            e.append(".git/extra", &format!("[filter \"ev\"]\n{}", e.clean()));
            e.append(".git/config", &format!("{include}\npath = extra\n{more}"));
            e.append(".gitattributes", "* filter=ev\n");
            assert!(e.check(&e.repo).is_some(), "{include}");
        }
    }

    #[test]
    fn no_filter_of_a_worktrees_settings_runs() {
        let Some(e) = Evil::new("linked") else { return };
        let linked = e.tmp.join("linked");
        git(&e.repo, &["worktree", "add", "-q", "../linked", "HEAD"]).unwrap();
        e.append(".git/config", &format!("[filter \"ev\"]\n{}", e.clean()));
        fs::write(linked.join(".gitattributes"), "* filter=ev\n").unwrap();
        fs::write(linked.join("f.txt"), "b\n").unwrap();
        assert!(e.check(&linked).is_some());
        // Its index is where its `.git` file says.
        assert!(stamp(&platform::app_path(&linked)).0[0].is_some());

        let Some(e) = Evil::new("wtconfig") else {
            return;
        };
        e.append(".git/config", "[extensions]\nworktreeConfig = true\n");
        let filter = format!("[filter \"ev\"]\n{}", e.clean());
        e.append(".git/config.worktree", &filter);
        e.append(".gitattributes", "* filter=ev\n");
        assert!(e.check(&e.repo).is_some());
    }

    #[test]
    fn no_filter_of_a_submodule_runs() {
        let Some(e) = Evil::new("submodule") else {
            return;
        };
        let sub = e.repo.join("sub");
        fs::create_dir_all(&sub).unwrap();
        Evil::fill(&sub);
        e.append(
            ".gitmodules",
            "[submodule \"sub\"]\npath = sub\nurl = ./sub\nignore = none\n",
        );
        git(&e.repo, &["add", "sub", ".gitmodules"]).unwrap();
        git(&e.repo, &["commit", "-q", "-m", "sub"]).unwrap();
        e.append(
            "sub/.git/config",
            &format!("[filter \"ev\"]\n{}", e.clean()),
        );
        e.append(".git/config", "[diff]\nignoreSubmodules = none\n");
        e.append("sub/.gitattributes", "* filter=ev\n");
        assert_eq!(e.check(&e.repo).unwrap().of("sub"), None);
        assert!(e.check(&sub).is_some());
        // Another commit checked out in it still shows.
        git(
            &sub,
            &["-c", "filter.ev.clean=", "commit", "-q", "-a", "-m", "y"],
        )
        .unwrap();
        e.ran();
        let st = status(&platform::app_path(&e.repo)).unwrap();
        assert_eq!(st.of("sub"), Some(State::Modified));
        assert!(!e.ran());
    }

    #[test]
    fn a_partial_clone_fetches_nothing() {
        let Some(e) = Evil::new("partial") else {
            return;
        };
        let other = e.tmp.join("other");
        fs::create_dir_all(&other).unwrap();
        Evil::fill(&other);
        e.append(
            ".git/config",
            &format!(
                "[core]\nrepositoryformatversion = 1\n[extensions]\npartialClone = o\n\
                 [protocol \"file\"]\nallow = always\n\
                 [remote \"o\"]\npromisor = true\nurl = {}\nuploadpack = \"{}\"\n",
                other.display().to_string().replace('\\', "/"),
                e.program()
            ),
        );
        // Without its tree HEAD can't be compared: git wants to fetch it.
        let tree = git(&e.repo, &["rev-parse", "HEAD^{tree}"]).unwrap();
        let object = e
            .repo
            .join(".git/objects")
            .join(&tree[..2])
            .join(&tree[2..]);
        fs::rename(object, e.tmp.join("tree")).unwrap();
        assert_eq!(e.check(&e.repo), None);
    }

    #[test]
    fn whose_a_filter_is() {
        let off =
            |listing: &str, scoped| own_from(listing.as_bytes(), scoped).map(|o| o.args.len() / 8);
        let mine = "global\0filter.lfs.clean\0";
        assert_eq!(off(mine, true), Ok(0));
        assert_eq!(off(&format!("{mine}local\0filter.x.clean\0"), true), Ok(1));
        assert_eq!(
            off(&format!("{mine}local\0lfs.extension.x.clean\0"), true),
            Ok(1)
        );
        assert_eq!(off("filter.lfs.clean\0core.x\0", false), Ok(1));
        assert_eq!(off("local\0", true), Err(Failed::No));
    }

    #[test]
    fn a_repository_and_whats_in_it() {
        let Some(e) = Evil::new("plain") else { return };
        let root = platform::app_path(&e.repo);
        fs::create_dir_all(e.repo.join("new/deep")).unwrap();
        fs::write(e.repo.join("new/deep/x"), "x").unwrap();
        assert_eq!(repo_of(&format!("{root}/new/deep")), Some(root.clone()));
        assert_eq!(repo_of(&format!("{root}/.git/objects")), None);
        assert_eq!(repo_of(&format!("{root}/a.zip!/x")), None);
        let st = status(&root).unwrap();
        let of = |p: &str| state_in(&root, &st, &format!("{root}{p}"));
        assert_eq!(of("/f.txt"), Some(State::Modified));
        assert_eq!(of("/new/deep/x"), Some(State::Untracked));
        assert_eq!(of(""), None);
        assert_eq!(of("2/f.txt"), None);

        // Reading it changes nothing git keeps; a commit does.
        let was = stamp(&root);
        let _ = status(&root);
        assert_eq!(stamp(&root), was);
        std::thread::sleep(Duration::from_millis(20));
        git(&e.repo, &["commit", "-q", "-a", "-m", "y"]).unwrap();
        assert_ne!(stamp(&root), was);

        // A `.git` that isn't a repository: nothing, rather than the one it's in.
        fs::create_dir_all(e.repo.join("new/.git")).unwrap();
        assert_eq!(status(&format!("{root}/new")), None);
    }
}
