//! Tests of `scripts/file-size.awk`, which `make sizes` runs on every Rust file.
#![allow(
    clippy::disallowed_methods,
    reason = "the tests start awk directly to run the script"
)]

use std::process::Command;
use tempfile::TempDir;

/// The script's exit code and output for one file with `content` at `path`.
fn check(path: &str, content: &str) -> (i32, String) {
    check_all(&[(path, content)])
}

/// Like `check`, for several files in one run.
fn check_all(files: &[(&str, &str)]) -> (i32, String) {
    let dir = TempDir::new().unwrap();
    for (path, content) in files {
        let file = dir.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, content).unwrap();
    }
    let output = Command::new("awk")
        .arg("-f")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/file-size.awk"
        ))
        .args(files.iter().map(|(path, _)| path))
        .current_dir(dir.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    (output.status.code().unwrap(), stdout)
}

#[test]
fn a_file_may_reach_its_limit_but_not_pass_it() {
    let production = (800, "Split it by feature or responsibility.");
    let test = (1500, "If it covers several features, split it by feature.");
    for (path, (limit, fix)) in [
        ("src/plan.rs", production),
        ("src/contests.rs", production),
        ("src/tests.rs", test),
        ("src/plan_tests.rs", test),
        ("src/test_support.rs", test),
        ("src/test_support/git.rs", test),
        ("tests/cli/support.rs", test),
    ] {
        assert_eq!(check(path, &"x\n".repeat(limit)), (0, String::new()));

        let (code, message) = check(path, &"x\n".repeat(limit + 1));

        assert_eq!(code, 1);
        let expected = format!("{path} has {} lines, {limit} are allowed. {fix}", limit + 1);
        assert!(message.starts_with(&expected), "{message}");
    }
}

#[test]
fn every_file_is_checked_on_its_own() {
    let (long, short) = ("x\n".repeat(801), "x\n".repeat(800));

    let (code, message) = check_all(&[("a.rs", &long), ("b.rs", &short), ("c.rs", &short)]);

    assert_eq!(code, 1);
    assert_eq!(message.lines().count(), 1, "{message}");
    assert!(message.starts_with("a.rs has 801 lines"), "{message}");
}

#[test]
fn inline_test_modules_do_not_count() {
    let module = "#[cfg(test)]\n#[allow(\n    dead_code,\n    reason = \"c\"\n)]\n\
                  pub(crate) mod a {\n    fn b() {\n    }\n}\n";
    let content = format!("{module}{}{module}", "x\n".repeat(800));

    assert_eq!(check("src/plan.rs", &content), (0, String::new()));
    assert_eq!(check("src/plan.rs", &format!("{content}x\n")).0, 1);
}

#[test]
fn other_test_only_items_count() {
    for item in [
        "#[cfg(test)]\nmod tests;\nmod real {\n}\n",
        "#[cfg(test)]\nstruct Clock {\n}\n\n",
    ] {
        let content = |filler| format!("{item}{}", "x\n".repeat(filler));

        assert_eq!(check("src/plan.rs", &content(796)).0, 0);
        assert_eq!(check("src/plan.rs", &content(797)).0, 1);
    }
}
