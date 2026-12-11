use std::path::PathBuf;

pub fn resolve_agy_program() -> String {
    if let Some(resolved) = crate::resolve_program("agy") {
        return resolved.to_string_lossy().into_owned();
    }
    #[cfg(target_os = "windows")]
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let candidate = PathBuf::from(local_app_data)
            .join("agy")
            .join("bin")
            .join("agy.exe");
        if candidate.is_file() {
            return candidate.to_string_lossy().into_owned();
        }
    }
    "agy".to_string()
}

pub fn parse_semver(raw: &str) -> Option<[u32; 3]> {
    let token = raw
        .split_whitespace()
        .find(|part| part.chars().next().is_some_and(|ch| ch.is_ascii_digit()))?;
    let mut parts = token.split('.').map(|part| {
        let digits: String = part.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        digits.parse::<u32>().ok()
    });
    Some([
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
        parts.next().flatten().unwrap_or(0),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_semver_with_suffix_and_missing_parts() {
        assert_eq!(parse_semver("agy 1.5.1-beta.2"), Some([1, 5, 1]));
        assert_eq!(parse_semver("agy 1.1"), Some([1, 1, 0]));
        assert_eq!(parse_semver("unknown"), None);
    }
}
