use std::fs;
use std::path::{Component, Path, PathBuf};

pub fn has_wildcard(text: &str) -> bool {
	text.contains(['*', '?'])
}

/// Expands `*` and `?` in any path component. Returns the matching files, sorted.
pub fn expand(pattern: &str) -> Vec<PathBuf> {
	let mut bases = vec![PathBuf::new()];

	for component in Path::new(pattern).components() {
		match component {
			Component::Normal(name) if has_wildcard(&name.to_string_lossy()) => {
				let name = name.to_string_lossy();
				let mut next = Vec::new();
				for base in &bases {
					let dir = if base.as_os_str().is_empty() { Path::new(".") } else { base.as_path() };
					let Ok(entries) = fs::read_dir(dir) else { continue };
					for entry in entries.flatten() {
						let file_name = entry.file_name();
						let file_name_text = file_name.to_string_lossy();
						// like a shell, `*` does not match dotfiles
						if file_name_text.starts_with('.') && !name.starts_with('.') {
							continue;
						}
						if matches(&name, &file_name_text) {
							next.push(base.join(&file_name));
						}
					}
				}
				bases = next;
			}
			other => {
				for base in &mut bases {
					base.push(other.as_os_str());
				}
			}
		}
	}

	bases.retain(|path| path.is_file());
	bases.sort();
	bases.dedup();
	bases
}

/// Matches `text` against a pattern with `*` (any run) and `?` (any char).
pub fn matches(pattern: &str, text: &str) -> bool {
	let pattern: Vec<char> = pattern.chars().collect();
	let text: Vec<char> = text.chars().collect();

	let (mut p, mut t) = (0, 0);
	let mut star: Option<(usize, usize)> = None;

	while t < text.len() {
		if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
			p += 1;
			t += 1;
		} else if p < pattern.len() && pattern[p] == '*' {
			star = Some((p, t));
			p += 1;
		} else if let Some((star_p, star_t)) = star {
			p = star_p + 1;
			t = star_t + 1;
			star = Some((star_p, star_t + 1));
		} else {
			return false;
		}
	}

	while p < pattern.len() && pattern[p] == '*' {
		p += 1;
	}
	p == pattern.len()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn wildcard_matching() {
		assert!(matches("*.wav", "a.wav"));
		assert!(matches("*.wav", ".wav"));
		assert!(!matches("*.wav", "a.wav.bak"));
		assert!(matches("a?c", "abc"));
		assert!(!matches("a?c", "ac"));
		assert!(matches("*a*b*", "xxaxxbxx"));
		assert!(!matches("*a*b*", "xxbxxaxx"));
		assert!(matches("exact", "exact"));
		assert!(!matches("exact", "exacts"));
	}
}
