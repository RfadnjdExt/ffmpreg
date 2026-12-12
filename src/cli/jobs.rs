use super::glob;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Job {
	pub input: String,
	pub output: PathBuf,
}

pub fn is_url(input: &str) -> bool {
	input.starts_with("http://") || input.starts_with("https://")
}

/// Expands glob patterns; plain paths and URLs pass through untouched.
pub fn expand_inputs(inputs: &[String]) -> Result<Vec<String>, String> {
	let mut expanded = Vec::new();
	for input in inputs {
		if is_url(input) || !glob::has_wildcard(input) {
			expanded.push(input.clone());
			continue;
		}
		let matches = glob::expand(input);
		if matches.is_empty() {
			return Err(format!("no files match '{input}'"));
		}
		expanded.extend(matches.into_iter().map(|p| p.to_string_lossy().into_owned()));
	}
	Ok(expanded)
}

/// Decides output paths. Several inputs, an existing directory, or a path with a
/// trailing separator mean `output` is a directory; otherwise it is the file itself.
pub fn plan(inputs: &[String], output: &Path) -> Result<Vec<Job>, String> {
	let text = output.to_string_lossy();
	let as_directory = inputs.len() > 1 || output.is_dir() || text.ends_with(['/', '\\']);

	if !as_directory {
		ensure_parent(output)?;
		return Ok(vec![Job { input: inputs[0].clone(), output: output.to_path_buf() }]);
	}

	fs::create_dir_all(output)
		.map_err(|e| format!("cannot create output directory '{}': {e}", output.display()))?;

	let mut seen = HashSet::new();
	let mut jobs = Vec::new();
	for input in inputs {
		let name =
			file_name(input).ok_or_else(|| format!("cannot derive a file name from '{input}'"))?;
		if !seen.insert(name.clone()) {
			return Err(format!("several inputs would write to '{}'", output.join(&name).display()));
		}
		jobs.push(Job { input: input.clone(), output: output.join(name) });
	}
	Ok(jobs)
}

fn ensure_parent(output: &Path) -> Result<(), String> {
	match output.parent() {
		Some(parent) if !parent.as_os_str().is_empty() => fs::create_dir_all(parent)
			.map_err(|e| format!("cannot create directory '{}': {e}", parent.display())),
		_ => Ok(()),
	}
}

fn file_name(input: &str) -> Option<String> {
	let name = if is_url(input) {
		let rest = input.split_once("://")?.1;
		let without_query = rest.split(['?', '#']).next()?;
		let (_, path) = without_query.split_once('/')?;
		path.trim_end_matches('/').rsplit('/').next()?.to_string()
	} else {
		Path::new(input).file_name()?.to_string_lossy().into_owned()
	};
	if name.is_empty() { None } else { Some(name) }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn names_from_paths_and_urls() {
		assert_eq!(file_name("dir/a.wav").as_deref(), Some("a.wav"));
		assert_eq!(file_name("https://x.io/a/b.wav?token=1#t").as_deref(), Some("b.wav"));
		assert_eq!(file_name("https://x.io"), None);
	}
}
