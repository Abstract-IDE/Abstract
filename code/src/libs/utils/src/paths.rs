//! Paths, as shown.

use std::path::Path;

/// `dir` to read: from `~`, and in `max` characters by keeping only the
/// first letter of as many of its parts as it takes, from the left. Its last
/// part is always whole.
pub fn display(dir: &Path, home: &str, max: usize) -> String {
    let path = match dir.strip_prefix(home).ok().filter(|_| !home.is_empty()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    };
    let mut parts: Vec<String> = path.split('/').map(String::from).collect();
    let last = parts.len() - 1;
    let mut len = path.chars().count();
    for part in &mut parts[..last] {
        if len <= max {
            break;
        }
        // A hidden directory keeps its dot.
        let short: String = part.chars().take(if part.starts_with('.') { 2 } else { 1 }).collect();
        len -= part.chars().count() - short.chars().count();
        *part = short;
    }
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_to_read() {
        let show = |p: &str, max| display(Path::new(p), "/home/me", max);
        assert_eq!(show("/home/me", 80), "~");
        assert_eq!(show("/home/me/a/b", 80), "~/a/b");
        assert_eq!(show("/home/meta/b", 80), "/home/meta/b");
        assert_eq!(show("/home/me/work/.config/nvim", 15), "~/w/.c/nvim");
        assert_eq!(show("/home/me/work/office/nvim", 16), "~/w/office/nvim");
        assert_eq!(display(Path::new("/a"), "", 80), "/a");
    }
}
