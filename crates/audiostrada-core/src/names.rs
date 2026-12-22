//! File names: made safe from what the user typed, and free of what a folder already holds.

use std::path::{Path, PathBuf};

/// `text` as a file name on every system: letters, digits, spaces, dashes and underscores.
pub fn clean(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    clean.trim().to_owned()
}

/// `name` for its first use, then "name (2)", "name (3)", before the extension.
pub fn numbered(name: &str, n: u32) -> String {
    if n < 2 {
        return name.to_owned();
    }
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    match path.extension() {
        Some(ext) => format!("{stem} ({n}).{}", ext.to_string_lossy()),
        None => format!("{stem} ({n})"),
    }
}

/// The first path of `dir` nothing has yet, `name` giving the names to try from 1.
pub fn free(dir: &Path, name: impl Fn(u32) -> String) -> PathBuf {
    let mut n = 1;
    loop {
        let path = dir.join(name(n));
        if !path.exists() {
            return path;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_and_numbered_before_the_extension() {
        assert_eq!(clean(" Lead/Vox: 1 "), "Lead_Vox_ 1");
        assert_eq!(numbered("kick.wav", 1), "kick.wav");
        assert_eq!(numbered("kick.wav", 2), "kick (2).wav");
        assert_eq!(numbered("pack", 3), "pack (3)");
    }

    #[test]
    fn a_free_name_skips_the_files_already_there() {
        let dir = crate::scratch::dir("names-free");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.wav"), b"x").unwrap();
        assert_eq!(free(&dir, |n| numbered("a.wav", n)), dir.join("a (2).wav"));
    }
}
