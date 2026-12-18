use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];

pub struct TextFile {
    pub target: String,
    pub path: PathBuf,
    pub name: String,
    pub image: bool,
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn is_image_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| IMAGE_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_drive_path(target: &str) -> bool {
    let bytes = target.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn has_scheme(target: &str) -> bool {
    let Some((scheme, _)) = target.split_once(':') else { return false };
    scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

fn file_url_path(target: &str) -> Option<String> {
    let rest = target.get(..7).filter(|p| p.eq_ignore_ascii_case("file://")).map(|_| &target[7..])?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_decode(rest.split(['?', '#']).next().unwrap_or(rest));
    let trimmed = decoded.strip_prefix('/').filter(|p| is_drive_path(p) || p.get(1..2) == Some(":"));
    Some(trimmed.map(str::to_string).unwrap_or(decoded))
}

fn local_path(target: &str, cwd: &Path, image_syntax: bool) -> Option<PathBuf> {
    if target.is_empty() || target.starts_with('#') {
        return None;
    }
    if let Some(path) = file_url_path(target) {
        return Some(PathBuf::from(path));
    }
    if is_drive_path(target) || target.starts_with('/') {
        return Some(PathBuf::from(target));
    }
    if !image_syntax || has_scheme(target) {
        return None;
    }
    Some(cwd.join(target))
}

fn code_fence(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = trimmed.chars().take_while(|c| *c == marker).count();
    (run >= 3).then_some((marker, run))
}

fn skip_code_span(chars: &[char], at: usize) -> usize {
    let run = chars[at..].iter().take_while(|c| **c == '`').count();
    let mut scan = at + run;
    while scan < chars.len() {
        if chars[scan] != '`' {
            scan += 1;
            continue;
        }
        let close = chars[scan..].iter().take_while(|c| **c == '`').count();
        if close == run {
            return scan + close;
        }
        scan += close;
    }
    at + run
}

fn matching_bracket(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut at = open;
    while at < chars.len() {
        match chars[at] {
            '\\' => at += 1,
            '`' => at = skip_code_span(chars, at) - 1,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn skip_spaces(chars: &[char], mut at: usize) -> usize {
    while chars.get(at).is_some_and(|c| *c == ' ' || *c == '\t') {
        at += 1;
    }
    at
}

fn parse_destination(chars: &[char], open: usize) -> Option<String> {
    let mut at = skip_spaces(chars, open + 1);
    let mut target = String::new();
    if chars.get(at) == Some(&'<') {
        at += 1;
        while *chars.get(at)? != '>' {
            target.push(chars[at]);
            at += 1;
        }
        at += 1;
    } else {
        let mut depth = 0;
        while let Some(&c) = chars.get(at) {
            match c {
                ' ' | '\t' => break,
                '(' => depth += 1,
                ')' if depth == 0 => break,
                ')' => depth -= 1,
                _ => {}
            }
            target.push(c);
            at += 1;
        }
    }
    at = skip_spaces(chars, at);
    if let Some(&quote) = chars.get(at).filter(|c| matches!(**c, '"' | '\'')) {
        at += 1;
        while *chars.get(at)? != quote {
            at += 1;
        }
        at = skip_spaces(chars, at + 1);
    }
    (chars.get(at) == Some(&')')).then_some(target)
}

fn line_targets(line: &str, targets: &mut Vec<(String, bool)>) {
    let chars: Vec<char> = line.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        match chars[at] {
            '\\' => at += 1,
            '`' => at = skip_code_span(&chars, at) - 1,
            '[' => {
                let target = matching_bracket(&chars, at)
                    .filter(|close| chars.get(close + 1) == Some(&'('))
                    .and_then(|close| parse_destination(&chars, close + 1));
                if let Some(target) = target {
                    targets.push((target, at > 0 && chars[at - 1] == '!'));
                }
            }
            _ => {}
        }
        at += 1;
    }
}

pub fn text_files(text: &str, cwd: &Path) -> Vec<TextFile> {
    let mut targets: Vec<(String, bool)> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in text.lines() {
        match (fence, code_fence(line)) {
            (None, Some(open)) => fence = Some(open),
            (Some((marker, run)), Some((m, r))) if m == marker && r >= run && line.trim().chars().all(|c| c == marker) => fence = None,
            (Some(_), _) => {}
            (None, None) => line_targets(line, &mut targets),
        }
    }
    let mut files: Vec<TextFile> = Vec::new();
    for (target, image_syntax) in targets {
        if files.iter().any(|f| f.target == target) {
            continue;
        }
        let Some(path) = local_path(&target, cwd, image_syntax) else { continue };
        let name = file_name(&path.to_string_lossy()).to_string();
        let image = is_image_name(&name);
        files.push(TextFile { target, path, name, image });
    }
    files
}

pub fn text_file_refs(text: &str, cwd: &Path, ref_prefix: &str) -> (Vec<Value>, Vec<(String, PathBuf)>) {
    let files = text_files(text, cwd);
    let mut values = Vec::with_capacity(files.len());
    let mut entries = Vec::with_capacity(files.len());
    for (n, file) in files.into_iter().enumerate() {
        let file_ref = format!("{ref_prefix}:f{n}");
        values.push(json!({ "target": file.target, "ref": file_ref, "name": file.name, "image": file.image }));
        entries.push((file_ref, file.path));
    }
    (values, entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(text: &str) -> Vec<String> {
        text_files(text, Path::new("/work")).into_iter().map(|f| f.target).collect()
    }

    #[test]
    fn extracts_images_and_links() {
        let files = text_files("see ![shot](C:\\a\\shot.png) and [report](C:/a/r.pdf).", Path::new("/work"));
        assert_eq!(files.len(), 2);
        assert_eq!((files[0].target.as_str(), files[0].name.as_str(), files[0].image), ("C:\\a\\shot.png", "shot.png", true));
        assert_eq!((files[1].target.as_str(), files[1].name.as_str(), files[1].image), ("C:/a/r.pdf", "r.pdf", false));
    }

    #[test]
    fn strips_angle_brackets_and_titles() {
        assert_eq!(targets("![a](<C:\\my dir\\a b.png> \"cap\") [b](C:\\x\\b.txt 'ttl')"), ["C:\\my dir\\a b.png", "C:\\x\\b.txt"]);
    }

    #[test]
    fn converts_file_urls() {
        let files = text_files("![a](file:///C:/x%20y/z.png) [b](file:///tmp/q.txt)", Path::new("/work"));
        assert_eq!(files[0].path, PathBuf::from("C:/x y/z.png"));
        assert_eq!(files[0].target, "file:///C:/x%20y/z.png");
        assert_eq!(files[1].path, PathBuf::from("/tmp/q.txt"));
    }

    #[test]
    fn ignores_urls_anchors_and_dedups() {
        assert!(targets("[a](http://x/y.png) ![b](https://x/y.png) [c](mailto:a@b.c) [d](#top)").is_empty());
        assert_eq!(targets("![a](C:\\a.png) ![b](C:\\a.png)"), ["C:\\a.png"]);
    }

    #[test]
    fn ignores_code_fences_and_spans() {
        let text = "```\n![a](C:\\a.png)\n```\n`![b](C:\\b.png)` and ![c](C:\\c.png)\n~~~md\n[d](C:\\d.txt)\n~~~";
        assert_eq!(targets(text), ["C:\\c.png"]);
    }

    #[test]
    fn resolves_relative_images_only() {
        let files = text_files("![a](out/a.png) [b](notes.txt) [c](pic.png)", Path::new("/work"));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, Path::new("/work").join("out/a.png"));
    }

    #[test]
    fn builds_refs() {
        let (values, entries) = text_file_refs("![a](C:\\a.png)", Path::new("."), "u1:0");
        assert_eq!(values[0], json!({ "target": "C:\\a.png", "ref": "u1:0:f0", "name": "a.png", "image": true }));
        assert_eq!(entries[0].0, "u1:0:f0");
    }
}
