// SPDX-License-Identifier: GPL-2.0-or-later
//! Writing bytes to a file or standard output.

use anyhow::{Context, Result};
use barq_core::render::OutputFormat;
use std::io::Write;
use std::path::Path;

/// Infer the output format from a filename's extension.
///
/// `-` means standard output and carries no format information, so it returns
/// `None` and lets the caller fall back.
pub fn format_from_path(path: &Path) -> Option<OutputFormat> {
    if path.as_os_str() == "-" {
        return None;
    }
    let ext = path.extension()?.to_str()?;
    OutputFormat::parse(ext).ok()
}

/// Write to `path`, or to standard output when it is `None` or `-`.
pub fn write(path: Option<&Path>, bytes: &[u8]) -> Result<()> {
    match path {
        Some(p) if p.as_os_str() != "-" => {
            std::fs::write(p, bytes).with_context(|| format!("could not write {}", p.display()))
        }
        _ => {
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            lock.write_all(bytes)
                .context("could not write to standard output")?;
            lock.flush().context("could not flush standard output")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn extensions_map_onto_formats() {
        let cases = [
            ("out.png", OutputFormat::Png),
            ("out.SVG", OutputFormat::Svg),
            ("label.pdf", OutputFormat::Pdf),
            ("print.eps", OutputFormat::Eps),
            ("anim.gif", OutputFormat::Gif),
            ("photo.jpg", OutputFormat::Jpeg),
            ("code.webp", OutputFormat::Webp),
            ("dir/sub/code.tiff", OutputFormat::Tiff),
        ];
        for (name, expected) in cases {
            assert_eq!(
                format_from_path(&PathBuf::from(name)),
                Some(expected),
                "{name}"
            );
        }
    }

    #[test]
    fn stdout_and_unknown_extensions_carry_no_format() {
        assert_eq!(format_from_path(&PathBuf::from("-")), None);
        assert_eq!(format_from_path(&PathBuf::from("code")), None);
        assert_eq!(format_from_path(&PathBuf::from("code.xcf")), None);
    }

    #[test]
    fn writing_to_a_path_creates_the_file_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.bin");
        write(Some(&path), b"\x00\x01\x02barq").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"\x00\x01\x02barq");
    }

    #[test]
    fn writing_to_an_unwritable_path_reports_the_path() {
        let err = write(Some(Path::new("/nonexistent-dir-barq/out.png")), b"x")
            .unwrap_err()
            .to_string();
        assert!(err.contains("out.png"), "{err}");
    }
}
