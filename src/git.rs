//! Thin wrappers around the git commands the tool runs.

use anyhow::{Result, bail};
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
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
    input: Option<String>,
) -> Result<String> {
    let output = output(dir, args, env, input)?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn output(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    input: Option<String>,
) -> Result<Output> {
    let mut child = Command::new("git")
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
        .map(|(input, mut stdin)| std::thread::spawn(move || stdin.write_all(input.as_bytes())));
    let output = child.wait_with_output()?;
    if let Some(writer) = writer {
        writer.join().expect("stdin writer panicked")?;
    }
    Ok(output)
}

/// Updates the remote-tracking branches of `repo` and drops deleted ones. A
/// repository without remotes succeeds without doing anything.
pub fn fetch(repo: &Path) -> Result<()> {
    let env = [("GIT_TERMINAL_PROMPT", OsStr::new("0"))];
    git_with(repo, &["fetch", "--prune", "--quiet"], &env, None).map(drop)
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

/// Whether `upstream` has a commit with the same patch as every commit on HEAD
/// that it lacks, as after a rebase merge. `git cherry` ignores merge commits,
/// which can hold changes of their own, so HEAD must have none.
pub fn patch_merged(worktree: &Path, upstream: &str) -> Result<bool> {
    let range = format!("{upstream}..HEAD");
    if git(worktree, &["rev-list", "--count", "--merges", &range])? != "0" {
        return Ok(false);
    }
    let cherry = git(worktree, &["cherry", upstream, "HEAD"])?;
    Ok(!cherry.lines().any(|line| line.starts_with('+')))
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
    let (mut links, mut regular, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    for path in paths.iter().map(String::as_str) {
        match fs::symlink_metadata(worktree.join(path)) {
            Ok(meta) if meta.is_symlink() => links.push(path),
            Ok(meta) if meta.is_file() => regular.push(path),
            _ => unknown.push(path),
        }
    }
    let mut oids = Vec::new();
    // git stores a symlink as a blob holding its target.
    for link in &links {
        let target = fs::read_link(worktree.join(link))?;
        let target = target.to_string_lossy().into_owned();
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

/// Every file in `worktree` that git wouldn't ignore. An empty scratch index
/// makes them all "other" files.
fn unignored_files(git_dir: &str, worktree: &Path) -> Result<Vec<String>> {
    let scratch = tempfile::TempDir::new()?;
    let index = scratch.path().join("index");
    let listing = git_with(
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
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

/// One line per item, as git's `--stdin` and `--batch` modes read them.
fn lines(items: &[impl AsRef<str>]) -> String {
    items
        .iter()
        .map(|item| format!("{}\n", item.as_ref()))
        .collect()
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
