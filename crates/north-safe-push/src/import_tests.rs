use crate::landing::root_commit_tests::{git_in, shell};

#[test]
fn import_publishes_an_old_branch_whose_docs_name_missing_files_and_refuses_a_launched_fleet_session() {
    let scratch = tempfile::tempdir().unwrap();
    let (origin, main) = (scratch.path().join("origin.git"), scratch.path().join("main"));
    git_in(scratch.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git_in(scratch.path(), &["init", "-q", "-b", "main", main.to_str().unwrap()]);
    git_in(&main, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git_in(&main, &["config", "safe-push.allowEmail", "fixture@example.invalid"]);
    std::fs::write(main.join("README.md"), "a project\n").unwrap();
    git_in(&main, &["add", "README.md"]);
    git_in(&main, &["commit", "-qm", "Start the project"]);
    git_in(&main, &["switch", "-q", "-c", "plan"]);
    std::fs::create_dir_all(main.join("docs")).unwrap();
    std::fs::write(main.join("docs/plan.md"), "The heroes live in `src/sim/heroes.ts`.\n").unwrap();
    git_in(&main, &["add", "docs/plan.md"]);
    git_in(&main, &["commit", "-qm", "Plan the heroes"]);
    let plan = git_in(&main, &["rev-parse", "HEAD"]);
    git_in(&main, &["switch", "-q", "main"]);
    git_in(&main, &["push", "-q", "origin", "main"]);
    git_in(&main, &["fetch", "-q", "origin"]);
    git_in(&main, &["remote", "set-head", "origin", "main"]);
    let shell = shell(&main, &scratch.path().join("state"));

    assert!(super::import(&shell, false, true).is_err());
    assert_eq!(git_in(&origin, &["for-each-ref", "refs/heads/plan"]), "");

    assert!(super::import(&shell, false, false).is_ok());
    assert_eq!(git_in(&origin, &["rev-parse", "refs/heads/plan"]), plan);
}
