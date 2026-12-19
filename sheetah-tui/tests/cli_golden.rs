use std::path::PathBuf;
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sheetah-tui"))
}

fn assert_golden(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var_os("SHEETAH_UPDATE_GOLDENS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).expect("create golden dir");
        std::fs::write(&path, actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "missing golden {} ({e}); regenerate with SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-tui --test cli_golden",
            path.display()
        )
    });
    assert_eq!(
        actual,
        expected,
        "golden {} mismatch; regenerate with SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-tui --test cli_golden",
        path.display()
    );
}

#[test]
fn golden_help() {
    let output = bin().arg("help").output().expect("run sheetah-tui help");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    assert_golden("cli_help.txt", &stdout);
}

#[test]
fn golden_commands() {
    let output = bin()
        .arg("commands")
        .output()
        .expect("run sheetah-tui commands");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    assert_golden("cli_commands.txt", &stdout);
}

#[test]
fn golden_completions_bash() {
    let output = bin()
        .args(["completions", "bash"])
        .output()
        .expect("run sheetah-tui completions bash");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    assert_golden("cli_completions_bash.txt", &stdout);
}
