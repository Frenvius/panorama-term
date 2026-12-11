use std::fs::File;
use std::io::Read;
use std::path::Path;

pub const MAX_READ_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum FsReadError {
    #[error("path is empty")]
    EmptyPath,
    #[error("path escapes session workspace")]
    OutsideWorkspace,
    #[error("target is not a regular file")]
    NotAFile,
    #[error("file exceeds 8 MiB limit")]
    TooLarge,
    #[error("file is not valid UTF-8")]
    InvalidUtf8,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn read_text_file(
    root: &Path,
    raw_path: &str,
    line: Option<usize>,
    limit: Option<usize>,
) -> Result<String, FsReadError> {
    if raw_path.trim().is_empty() {
        return Err(FsReadError::EmptyPath);
    }
    let canonical_root = std::fs::canonicalize(root)?;
    let requested = Path::new(raw_path);
    let candidate = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        canonical_root.join(requested)
    };
    let file = File::open(&candidate)?;
    let canonical_target = std::fs::canonicalize(&candidate)?;
    let canonical_root = std::fs::canonicalize(&canonical_root)?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err(FsReadError::OutsideWorkspace);
    }
    let opened = same_file::Handle::from_file(file.try_clone()?)?;
    if opened != same_file::Handle::from_path(&canonical_target)? {
        return Err(FsReadError::OutsideWorkspace);
    }
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(FsReadError::NotAFile);
    }
    if metadata.len() > MAX_READ_BYTES as u64 {
        return Err(FsReadError::TooLarge);
    }

    let mut bytes = Vec::new();
    file.take((MAX_READ_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_READ_BYTES {
        return Err(FsReadError::TooLarge);
    }
    let text = String::from_utf8(bytes).map_err(|_| FsReadError::InvalidUtf8)?;
    Ok(slice_lines(&text, line, limit))
}

fn slice_lines(text: &str, line: Option<usize>, limit: Option<usize>) -> String {
    if line.is_none() && limit.is_none() {
        return text.to_string();
    }
    let start = line.unwrap_or(1).saturating_sub(1);
    let max_lines = limit.unwrap_or(usize::MAX);
    text.lines()
        .skip(start)
        .take(max_lines)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
        #[cfg(windows)]
        return std::os::windows::fs::symlink_file(target, link);
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, link);
    }

    #[test]
    fn rejects_symlink_pointing_outside_root() {
        let base = std::env::temp_dir().join(format!("panorama-fs-read-{}", std::process::id()));
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.txt");
        std::fs::write(&secret, "secret").unwrap();
        let result = match symlink_file(&secret, &root.join("link.txt")) {
            Ok(()) => Some(read_text_file(&root, "link.txt", None, None)),
            Err(_) => None,
        };
        let _ = std::fs::remove_dir_all(&base);
        if let Some(result) = result {
            assert!(matches!(result, Err(FsReadError::OutsideWorkspace)));
        }
    }
}
