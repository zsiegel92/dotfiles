//! VS Code launches, with source locations supplied by the preview renderer.
use crate::{actions::launch, preview::LineLocation};
use anyhow::Result;
use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

fn location_arg(path: &Path, line: Option<usize>) -> OsString {
    let mut argument = path.as_os_str().to_owned();
    if let Some(line) = line {
        argument.push(format!(":{}:1", line.max(1)));
    }
    argument
}

pub fn open(path: &Path, line: Option<usize>) -> Result<()> {
    let target = location_arg(path, line);
    if line.is_some() {
        launch("code", &[OsStr::new("--goto"), &target])
    } else {
        launch("code", &[&target])
    }
}

pub fn open_diff(left: &Path, right: &Path, location: LineLocation) -> Result<()> {
    let original = location_arg(left, location.left);
    let modified = location_arg(right, location.right);
    let has_location = location.left.is_some() || location.right.is_some();
    if !has_location {
        return launch("code", &[OsStr::new("--diff"), &original, &modified]);
    }

    // Best effort: VS Code currently parses the line positions but may
    // discard the selection when constructing the diff editor.
    launch(
        "code",
        &[
            OsStr::new("--diff"),
            OsStr::new("--goto"),
            &original,
            &modified,
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_arguments_keep_paths_and_line_numbers_together() {
        assert_eq!(
            location_arg(Path::new("/tmp/a file:old.rs"), Some(42)),
            "/tmp/a file:old.rs:42:1"
        );
        assert_eq!(
            location_arg(Path::new("/tmp/a file.rs"), None),
            "/tmp/a file.rs"
        );
    }
}
