//! This crate must never answer a `CS::MessageBoxDialog` for the player: the source may capture a
//! dialog and read its fields, never press anything on it. (A rows-only build once pressed OK on the
//! "save data is corrupted" box, `GetGR_System_Message id=401106`, run br-20260913-154820-c63f.)
//! Pinned by a source scan because a deletion cannot be proven by a run. Comments are stripped
//! before the scan.

use std::path::{Path, PathBuf};

/// Names that only ever appear in code that presses a button on a live dialog.
const DECIDE_CALLS: &[&str] = &[
    "MSGBOX_OK_HANDLER_RVA",
    "MSGBOX_ONDECIDE_RVA",
    "MsgBoxRva::OkHandler",
    "MsgBoxRva::OnDecide",
    "MsgBoxRva::ForceStop",
    "force_dismiss_startup_dialog",
];

/// Dialog fields meaning "which button was chosen" or "how far along the decide is". Reading them
/// is allowed (the save flow and the blocking oracle do); only a write is banned.
const DECIDE_FIELDS: &[&str] = &[
    "MSGBOX_BUTTON_COUNT_25E8_OFFSET",
    "MSGBOX_DEFAULT_CURSOR_25E0_OFFSET",
    "MSGBOX_CONFIRM_LATCH_1BC0_OFFSET",
    "MSGBOX_FADE_CURRENT_1278_OFFSET",
    "MSGBOX_JOB_RESULT_STATE_1E8_OFFSET",
    "0x25e0",
    "0x25e8",
    "0x1bc0",
];

fn source_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("the crate's own src directory is readable") {
        let path = entry.expect("a readable directory entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Drop `//` comments, so a note describing deleted code is not read as code. Block comments are
/// left alone (this crate uses none).
fn code_only(line: &str) -> &str {
    match line.find("//") {
        Some(at) => &line[..at],
        None => line,
    }
}

#[test]
fn no_source_file_presses_a_button_on_a_message_box() {
    let mut files = Vec::new();
    rust_sources(&source_root(), &mut files);
    assert!(
        files.len() > 50,
        "the scan found only {} source files, so it is looking in the wrong place",
        files.len()
    );
    let mut offences = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("a readable source file");
        for (number, line) in text.lines().enumerate() {
            let code = code_only(line);
            for name in DECIDE_CALLS {
                if code.contains(name) {
                    offences.push(format!("{}:{}: {name}", file.display(), number + 1));
                }
            }
            if !code.contains("*mut") {
                continue;
            }
            for field in DECIDE_FIELDS {
                if code.contains(field) {
                    offences.push(format!("{}:{}: writes {field}", file.display(), number + 1));
                }
            }
        }
    }
    assert!(
        offences.is_empty(),
        "no build of this crate may answer a message box for the player, but these lines do:\n  {}",
        offences.join("\n  ")
    );
}
