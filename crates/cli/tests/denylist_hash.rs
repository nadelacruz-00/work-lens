use std::process::Command;
use worklens_core::leak::entry_for;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("denylist-hash")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn single_quoted_phrase_prints_entry_line() {
    let out = run(&["Acme Corp"]);
    assert!(out.status.success(), "exit status: {:?}", out.status);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("{}\n", entry_for("Acme Corp").unwrap())
    );
}

#[test]
fn separate_args_are_joined_with_single_spaces() {
    let out = run(&["Acme", "Corp"]);
    assert!(out.status.success(), "exit status: {:?}", out.status);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("{}\n", entry_for("Acme Corp").unwrap())
    );
}

#[test]
fn missing_phrase_is_a_usage_error() {
    let out = run(&[]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("<PHRASE>"), "stderr: {stderr}");
}

#[test]
fn five_word_phrase_is_rejected_with_exit_2() {
    let out = run(&["one two three four five"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("at most 4 words"), "stderr: {stderr}");
}

#[test]
fn phrase_without_words_is_rejected_with_exit_2() {
    let out = run(&["  "]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("no words"), "stderr: {stderr}");
}
