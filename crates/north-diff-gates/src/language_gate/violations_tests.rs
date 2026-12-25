use super::violations::violations;
use std::path::Path;
use std::process::Command;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn commit(repo: &Path, files: &[(&str, &str)]) -> String {
    for (path, content) in files {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "c"]);
    git(repo, &["rev-parse", "HEAD"])
}

fn library_list(globs: &[&str]) -> String {
    let entries: Vec<_> = globs
        .iter()
        .map(|glob| format!(r#"{{"glob":"{glob}","class":"python","gap":"library","provenance":"approved"}}"#))
        .collect();
    format!(r#"{{"entries":[{}]}}"#, entries.join(","))
}

#[test]
fn new_python_file_passes_only_under_a_library_entry_already_in_the_base_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    let base = commit(repo, &[(".language-allowlist.json", &library_list(&["assets/*.py"]))]);
    let approved = commit(repo, &[("assets/rock.py", "import bpy\n")]);
    assert_eq!(violations(repo, &base, &approved).unwrap(), Vec::<String>::new());
    git(repo, &["reset", "-q", "--hard", &base]);
    let unlisted = commit(repo, &[("tools/rock.py", "import bpy\n")]);
    let refused = violations(repo, &base, &unlisted).unwrap();
    assert!(refused.len() == 1 && refused[0].starts_with("tools/rock.py: R1"), "{refused:?}");
    git(repo, &["reset", "-q", "--hard", &base]);
    let same_change = commit(
        repo,
        &[
            (".language-allowlist.json", &library_list(&["assets/*.py", "late/*.py"])),
            ("late/rock.py", "import bpy\n"),
        ],
    );
    let refused = violations(repo, &base, &same_change).unwrap();
    assert!(refused.len() == 1 && refused[0].starts_with("late/rock.py: R1"), "{refused:?}");
}
