//! Thin wrappers around the git commands the tool runs.

use anyhow::{Result, bail};
use jiff::Timestamp;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_with(dir, args, &[], None)
}

/// Runs git in `dir` with extra environment variables, feeding `input` on
/// stdin, and returns its trimmed stdout.
fn git_with(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    input: Option<Vec<u8>>,
) -> Result<String> {
    let stdout = git_raw(dir, args, env, input)?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

/// Like `git_with`, but returns stdout byte for byte.
fn git_raw(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    input: Option<Vec<u8>>,
) -> Result<Vec<u8>> {
    let output = output(dir, args, env, input)?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

/// Config that changes what git prints, set for every command so the user's or
/// the repository's config can't change what the checks read. Add a setting
/// here, not as a flag on one command, unless no single key covers it: the
/// `submodule.<name>.ignore` settings in `.gitmodules` need
/// `--ignore-submodules=none` on the command.
const PINNED_CONFIG: [&str; 2] = [
    // Subjects compare as UTF-8, so different subjects can't decode alike.
    "i18n.logOutputEncoding=UTF-8",
    "log.showSignature=false",
];

/// Runs git in `dir`. Every git command goes through here.
fn output(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    input: Option<Vec<u8>>,
) -> Result<Output> {
    #[allow(clippy::disallowed_methods, reason = "the one place that starts git")]
    let mut command = Command::new("git");
    for setting in PINNED_CONFIG {
        command.args(["-c", setting]);
    }
    let mut child = command
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(env.iter().copied())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Write from a thread, so a full stdout pipe can't block the write.
    let writer = input
        .zip(child.stdin.take())
        .map(|(input, mut stdin)| std::thread::spawn(move || stdin.write_all(&input)));
    let output = child.wait_with_output()?;
    if let Some(writer) = writer {
        writer.join().expect("stdin writer panicked")?;
    }
    Ok(output)
}

/// Updates the remote-tracking branches of every remote of `repo` and drops
/// deleted ones. A repository without remotes succeeds without doing anything.
pub fn fetch(repo: &Path) -> Result<()> {
    let env = [("GIT_TERMINAL_PROMPT", OsStr::new("0"))];
    git_with(repo, &["fetch", "--all", "--prune", "--quiet"], &env, None).map(drop)
}

/// The branch checked out in `worktree`, or `None` for a detached HEAD.
pub fn current_branch(worktree: &Path) -> Result<Option<String>> {
    let branch = git(worktree, &["branch", "--show-current"])?;
    Ok(Some(branch).filter(|name| !name.is_empty()))
}

/// Number of commits on HEAD that no remote-tracking branch contains.
pub fn unpushed_commits(worktree: &Path) -> Result<usize> {
    Ok(git(
        worktree,
        &["rev-list", "--count", "HEAD", "--not", "--remotes"],
    )?
    .parse()?)
}

/// The branch `origin/HEAD` points to, even if `origin` no longer has it.
pub fn remote_head(repo: &Path) -> Option<String> {
    // Not `--short`, which prints `remotes/origin/<branch>` when a local
    // branch named `origin/<branch>` exists.
    let head = git(repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]).ok()?;
    head.strip_prefix("refs/remotes/origin/")
        .map(str::to_string)
}

/// The branch `origin/HEAD` points to, else `main` or `master`, whichever
/// `origin` has first. A dangling `origin/HEAD` counts as missing.
pub fn default_branch(repo: &Path) -> Option<String> {
    let head = remote_head(repo);
    head.as_deref()
        .into_iter()
        .chain(["main", "master"])
        .find(|name| {
            let reference = format!("refs/remotes/origin/{name}");
            git(repo, &["rev-parse", "--verify", "--quiet", &reference]).is_ok()
        })
        .map(str::to_string)
}

/// Whether `repo` has any remote.
pub fn has_remote(repo: &Path) -> Result<bool> {
    Ok(!git(repo, &["remote"])?.is_empty())
}

/// The local branch `init.defaultBranch` names, else `main` or `master`,
/// whichever exists first.
pub fn local_default_branch(repo: &Path) -> Option<String> {
    let configured = git(repo, &["config", "init.defaultBranch"]).ok();
    configured
        .into_iter()
        .chain(["main".to_string(), "master".to_string()])
        .find(|name| {
            let reference = format!("refs/heads/{name}");
            git(repo, &["rev-parse", "--verify", "--quiet", &reference]).is_ok()
        })
}

/// Number of commits on HEAD that `upstream` lacks.
pub fn missing_commits(worktree: &Path, upstream: &str) -> Result<usize> {
    Ok(git(
        worktree,
        &["rev-list", "--count", &format!("{upstream}..HEAD")],
    )?
    .parse()?)
}

/// Commits on HEAD that `upstream` lacks and for which it has no commit with
/// the same patch, as after a rebase merge. Like `git cherry`, but whitespace
/// counts. Merge commits can hold changes of their own that patches don't
/// show, so every merge commit upstream lacks is unmatched. An empty result
/// means the patch check passes.
pub fn unmatched_commits(worktree: &Path, upstream: &str) -> Result<Vec<String>> {
    let range = format!("{upstream}..HEAD");
    let merges = git(worktree, &["rev-list", "--merges", &range])?;
    let upstream_ids: HashSet<String> = patch_ids(worktree, &format!("HEAD..{upstream}"))?
        .into_iter()
        .map(|(patch, _)| patch)
        .collect();
    let unmatched = patch_ids(worktree, &range)?
        .into_iter()
        .filter(|(patch, _)| !upstream_ids.contains(patch))
        .map(|(_, commit)| commit);
    Ok(merges
        .lines()
        .map(str::to_string)
        .chain(unmatched)
        .collect())
}

/// Whitespace-sensitive patch IDs of the non-merge commits in `range`, each
/// with its commit. Commits with an empty patch are left out.
fn patch_ids(worktree: &Path, range: &str) -> Result<Vec<(String, String)>> {
    let log = git_raw(
        worktree,
        &[
            "log",
            "-p",
            // A fixed header, so log settings in the user's config can't change
            // what `patch-id` reads.
            "--format=commit %H",
            "--no-merges",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            // Config and `.gitmodules` can hide submodule changes, which would
            // leave a commit with an empty patch that counts as merged.
            "--ignore-submodules=none",
            "--submodule=short",
            // `patch-id` hashes binary changes by their full blob IDs.
            "--full-index",
            range,
        ],
        &[],
        None,
    )?;
    let ids = git_with(worktree, &["patch-id", "--verbatim"], &[], Some(log))?;
    Ok(ids
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(patch, commit)| (patch.to_string(), commit.to_string()))
        .collect())
}

/// Whether `upstream`, since it split off from HEAD, has a commit with the same
/// subject and author email as each of `commits`, which must be on HEAD and
/// missing from `upstream`. Weaker evidence than a patch: it holds after a
/// rebase that changed a commit, but also for an unrelated commit that happens
/// to share both.
pub fn subjects_merged(worktree: &Path, upstream: &str, commits: &[String]) -> Result<bool> {
    subjects_match(worktree, upstream, &[&format!("HEAD..{upstream}")], commits)
}

/// Like `subjects_merged`, but the matches must come from `origin/<branch>`,
/// which must be merged into `upstream`. Only the branch's own commits count:
/// with `--first-parent`, commits that a merge of the default branch brought
/// into it stay out.
pub fn branch_subjects_merged(
    worktree: &Path,
    branch: &str,
    upstream: &str,
    commits: &[String],
) -> Result<bool> {
    let remote = format!("refs/remotes/origin/{branch}");
    // Also fails when the remote branch doesn't exist.
    let args = ["merge-base", "--is-ancestor", &remote, upstream];
    if !output(worktree, &args, &[], None)?.status.success() {
        return Ok(false);
    }
    let source = ["--first-parent", &format!("HEAD..{remote}")];
    subjects_match(worktree, upstream, &source, commits)
}

/// Whether the commits `source` selects have the subject and author email of
/// each of `commits`.
fn subjects_match(
    worktree: &Path,
    upstream: &str,
    source: &[&str],
    commits: &[String],
) -> Result<bool> {
    let source_subjects: HashSet<(String, String)> =
        authored_subjects(worktree, source)?.into_values().collect();
    let head = authored_subjects(worktree, &[&format!("{upstream}..HEAD")])?;
    Ok(commits.iter().all(|commit| {
        head.get(commit)
            .is_some_and(|key| source_subjects.contains(key))
    }))
}

/// Author email, lowercased, and subject of each commit `selection` picks, by
/// commit.
fn authored_subjects(
    worktree: &Path,
    selection: &[&str],
) -> Result<HashMap<String, (String, String)>> {
    let mut args = vec!["log", "--format=%H%x00%ae%x00%s"];
    args.extend_from_slice(selection);
    let log = git(worktree, &args)?;
    Ok(log
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\0');
            let commit = fields.next()?.to_string();
            let email = fields.next()?.to_lowercase();
            Some((commit, (email, fields.next()?.to_string())))
        })
        .collect())
}

/// Whether `worktree` is a shallow clone in which HEAD and `upstream` have no
/// merge base, so the merge checks can't tell what upstream has.
pub fn shallow_without_merge_base(worktree: &Path, upstream: &str) -> Result<bool> {
    if git(worktree, &["rev-parse", "--is-shallow-repository"])? != "true" {
        return Ok(false);
    }
    let merge_base = output(worktree, &["merge-base", upstream, "HEAD"], &[], None)?;
    Ok(merge_base.status.code() == Some(1))
}

/// Whether merging HEAD into `upstream` leaves `upstream`'s tree unchanged, as
/// after a squash merge. The merge writes its objects to a scratch directory
/// that is deleted afterwards, so the repository stays untouched.
pub fn tree_merged(worktree: &Path, upstream: &str) -> Result<bool> {
    let common_dir = git(
        worktree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let scratch = tempfile::TempDir::new()?;
    let objects = Path::new(&common_dir).join("objects");
    let env = [
        ("GIT_OBJECT_DIRECTORY", scratch.path().as_os_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects.as_os_str()),
    ];
    let output = output(
        worktree,
        &[
            "merge-tree",
            "--write-tree",
            "--allow-unrelated-histories",
            upstream,
            "HEAD",
        ],
        &env,
        None,
    )?;
    match output.status.code() {
        Some(0) => {}
        // Conflicts: HEAD changes something `upstream` doesn't have.
        Some(1) => return Ok(false),
        _ => bail!(
            "git merge-tree failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let merged = stdout.lines().next().unwrap_or_default();
    Ok(merged == git(worktree, &["rev-parse", &format!("{upstream}^{{tree}}")])?)
}

/// The git directory that `worktree`'s `.git` file points to. `None` when
/// `.git` is missing, a directory or unreadable.
pub fn linked_git_dir(worktree: &Path) -> Option<PathBuf> {
    let content = fs::read_to_string(worktree.join(".git")).ok()?;
    let target = content.strip_prefix("gitdir:")?.trim();
    Some(worktree.join(target))
}

/// The main repository that an orphaned worktree's `.git` file names through
/// `<repo>/.git/worktrees/<name>`. The repository may no longer exist.
pub fn main_repository(worktree: &Path) -> Option<PathBuf> {
    let git_dir = linked_git_dir(worktree)?;
    let worktrees = git_dir.parent()?;
    let dot_git = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees" || dot_git.file_name()? != ".git" {
        return None;
    }
    dot_git.parent().map(Path::to_path_buf)
}

/// Whether `path` is the root of a non-bare repository.
pub fn is_repository(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.join(".git").is_dir()
}

/// Files in `worktree` that git wouldn't ignore, checked against the object
/// store of `git_dir` without writing to it. Returns how many files were checked
/// and the paths whose content the store lacks. Nested repositories count as
/// unknown.
pub fn unknown_files(git_dir: &Path, worktree: &Path) -> Result<(usize, Vec<String>)> {
    let git_dir = format!("--git-dir={}", git_dir.display());
    let paths = unignored_files(&git_dir, worktree)?;
    let (links, regular, mut unknown) = classify(worktree, &paths);
    let mut oids = Vec::new();
    // git stores a symlink as a blob holding its target.
    for link in &links {
        let target = fs::read_link(worktree.join(link))?;
        let target = target.as_os_str().as_bytes().to_vec();
        let args = [git_dir.as_str(), "hash-object", "--stdin"];
        oids.push(git_with(worktree, &args, &[], Some(target))?);
    }
    let args = [
        git_dir.as_str(),
        "hash-object",
        "--no-filters",
        "--stdin-paths",
    ];
    let hashes = git_with(worktree, &args, &[], Some(lines(&regular)))?;
    oids.extend(hashes.lines().map(str::to_string));
    let args = [git_dir.as_str(), "cat-file", "--batch-check"];
    let report = git_with(worktree, &args, &[], Some(lines(&oids)))?;
    if report.lines().count() != links.len() + regular.len() {
        bail!("git hashed a different number of files than it was given");
    }
    let missing = links
        .into_iter()
        .chain(regular)
        .zip(report.lines())
        .filter(|(_, line)| line.ends_with(" missing"))
        .map(|(path, _)| path);
    unknown.extend(missing);
    unknown.sort_unstable();
    Ok((
        paths.len(),
        unknown.into_iter().map(str::to_string).collect(),
    ))
}

/// Splits `paths` into symlinks, regular files git can hash by path, and
/// paths that count as unknown, such as directories of nested repositories.
fn classify<'a>(
    worktree: &Path,
    paths: &'a [String],
) -> (Vec<&'a str>, Vec<&'a str>, Vec<&'a str>) {
    let (mut links, mut regular, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    for path in paths.iter().map(String::as_str) {
        match fs::symlink_metadata(worktree.join(path)) {
            Ok(meta) if meta.is_symlink() => links.push(path),
            // `--stdin-paths` reads one path per line, unquotes a leading `"`
            // and drops a trailing `\r`, so such names would hash another file.
            Ok(meta)
                if meta.is_file() && !path.contains(['\n', '\r']) && !path.starts_with('"') =>
            {
                regular.push(path)
            }
            _ => unknown.push(path),
        }
    }
    (links, regular, unknown)
}

/// Every file in `worktree` that git wouldn't ignore. An empty scratch index
/// makes them all "other" files.
fn unignored_files(git_dir: &str, worktree: &Path) -> Result<Vec<String>> {
    let scratch = tempfile::TempDir::new()?;
    let index = scratch.path().join("index");
    // Untrimmed, so a name that starts or ends with whitespace stays intact.
    // A name that isn't UTF-8 changes and then counts as unknown.
    let listing = git_raw(
        worktree,
        &[
            git_dir,
            "--work-tree=.",
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
        ],
        &[("GIT_INDEX_FILE", index.as_os_str())],
        None,
    )?;
    Ok(listing
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

/// One line per item, as git's `--stdin` and `--batch` modes read them.
fn lines(items: &[impl AsRef<str>]) -> Vec<u8> {
    items
        .iter()
        .map(|item| format!("{}\n", item.as_ref()))
        .collect::<String>()
        .into_bytes()
}

/// A linked worktree as `git worktree list` reports it.
#[derive(Debug)]
pub struct LinkedWorktree {
    pub path: PathBuf,
    /// The lock reason, empty when none was given; `None` when not locked.
    pub locked: Option<String>,
}

/// The main worktree of `repo`, or the bare repository, and its linked
/// worktrees, including ones whose folder is gone.
pub fn list_worktrees(repo: &Path) -> Result<(PathBuf, Vec<LinkedWorktree>)> {
    let listing = git_raw(repo, &["worktree", "list", "--porcelain", "-z"], &[], None)?;
    let listing = String::from_utf8_lossy(&listing);
    // Each attribute ends with NUL, each record with one more.
    let mut records = listing
        .split("\0\0")
        .filter(|record| !record.is_empty())
        .map(parse_worktree);
    let Some(main) = records.next() else {
        bail!("git worktree list printed no main worktree");
    };
    Ok((main.path, records.collect()))
}

fn parse_worktree(record: &str) -> LinkedWorktree {
    let mut worktree = LinkedWorktree {
        path: PathBuf::new(),
        locked: None,
    };
    for attribute in record.split('\0') {
        let (key, value) = attribute.split_once(' ').unwrap_or((attribute, ""));
        match key {
            "worktree" => worktree.path = PathBuf::from(value),
            "locked" => worktree.locked = Some(value.to_string()),
            _ => {}
        }
    }
    worktree
}

/// When git last saw `worktree` in use: the newest of its HEAD reflog and index
/// modification times and HEAD's committer date. `None` when none can be read.
pub fn last_activity(worktree: &Path) -> Option<Timestamp> {
    let git_dir = git(worktree, &["rev-parse", "--absolute-git-dir"]).map(PathBuf::from);
    let modified = git_dir.iter().flat_map(|dir| {
        ["logs/HEAD", "index"]
            .map(|file| fs::metadata(dir.join(file)).and_then(|meta| meta.modified()))
    });
    let modified = modified
        .flatten()
        .filter_map(|time| Timestamp::try_from(time).ok());
    let args = ["log", "-1", "--format=%ct", "HEAD"];
    let committed = git(worktree, &args)
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .and_then(|seconds| Timestamp::from_second(seconds).ok());
    modified.chain(committed).max()
}

/// Number of uncommitted or untracked paths in `worktree`; ignored files don't
/// count. It doesn't refresh the index, so the check never changes the index
/// time that `last_activity` reads.
pub fn local_changes(worktree: &Path) -> Result<usize> {
    let args = [
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ];
    Ok(git(worktree, &args)?.lines().count())
}

/// Drops the metadata of worktrees whose folders no longer exist.
pub fn prune_worktrees(repo: &Path) -> Result<()> {
    git(repo, &["worktree", "prune"]).map(drop)
}

pub fn branch_sha(repo: &Path, branch: &str) -> Result<String> {
    git(repo, &["rev-parse", &format!("refs/heads/{branch}")])
}

/// Removes `worktree` with its uncommitted, untracked and ignored files. A locked
/// worktree still fails.
pub fn remove_worktree(repo: &Path, worktree: &Path) -> Result<()> {
    let worktree = worktree.to_string_lossy();
    git(repo, &["worktree", "remove", "--force", "--", &worktree]).map(drop)
}

pub fn delete_branch(repo: &Path, branch: &str) -> Result<()> {
    git(repo, &["branch", "-D", "--", branch]).map(drop)
}
