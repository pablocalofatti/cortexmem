use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const DEFAULT_PROJECT: &str = "default";
const GIT_DIR_NAME: &str = ".git";
const BARE_REPO_SUFFIX: &str = ".git";
pub(crate) const GIT_ENV_OVERRIDES: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
];

#[derive(Debug, Clone, Default)]
pub struct ProjectAliases {
    exact: BTreeMap<String, String>,
    globs: Vec<(String, String)>,
}

impl ProjectAliases {
    pub fn new(map: &BTreeMap<String, String>) -> Self {
        let mut exact = BTreeMap::new();
        let mut globs = Vec::new();
        for (pattern, target) in map {
            if pattern.contains(['*', '?']) {
                globs.push((pattern.clone(), target.clone()));
            } else {
                exact.insert(pattern.clone(), target.clone());
            }
        }
        globs.sort_by(|a, b| b.0.chars().count().cmp(&a.0.chars().count()));
        Self { exact, globs }
    }

    pub fn resolve(&self, name: &str) -> Option<&str> {
        if let Some(target) = self.exact.get(name) {
            return Some(target);
        }
        self.globs
            .iter()
            .find(|(pattern, _)| glob_matches(pattern, name))
            .map(|(_, target)| target.as_str())
    }

    pub fn canonicalize(&self, name: &str) -> String {
        self.resolve(name).unwrap_or(name).to_string()
    }

    pub fn expand_filters(&self, names: &[String], stored: &[String]) -> Vec<String> {
        let mut expanded: Vec<String> = Vec::with_capacity(names.len() * 2);
        for name in names {
            for candidate in [name.clone(), self.canonicalize(name)] {
                if !expanded.contains(&candidate) {
                    expanded.push(candidate);
                }
            }
        }
        let canonical: Vec<String> = expanded.iter().map(|n| self.canonicalize(n)).collect();
        for name in stored {
            if !expanded.contains(name) && canonical.contains(&self.canonicalize(name)) {
                expanded.push(name.clone());
            }
        }
        expanded
    }
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                backtrack = Some((p, t));
                p += 1;
            }
            Some(&c) if c == '?' || c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match backtrack {
                Some((star, matched)) => {
                    p = star + 1;
                    t = matched + 1;
                    backtrack = Some((star, matched + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

pub fn detect_project_in(dir: &Path, aliases: &ProjectAliases) -> String {
    let Some(repo) = git_repo_paths(dir) else {
        let name = dir_name(dir).unwrap_or_else(|| DEFAULT_PROJECT.to_string());
        return aliases.canonicalize(&name);
    };
    if let Some(target) =
        dir_name(&repo.toplevel).and_then(|n| aliases.resolve(&n).map(String::from))
    {
        return target;
    }
    match main_repo_name(&repo.common_dir).or_else(|| dir_name(&repo.toplevel)) {
        Some(name) => aliases.canonicalize(&name),
        None => DEFAULT_PROJECT.to_string(),
    }
}

struct GitRepoPaths {
    toplevel: PathBuf,
    common_dir: PathBuf,
}

fn git_repo_paths(dir: &Path) -> Option<GitRepoPaths> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for var in GIT_ENV_OVERRIDES {
        command.env_remove(var);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let mut lines = stdout.lines().map(str::trim).filter(|l| !l.is_empty());
    let toplevel = PathBuf::from(lines.next()?);
    let common_dir = PathBuf::from(lines.next()?);
    if !toplevel.is_absolute() || !common_dir.is_absolute() {
        return None;
    }
    Some(GitRepoPaths {
        toplevel,
        common_dir,
    })
}

fn main_repo_name(common_dir: &Path) -> Option<String> {
    let name = common_dir.file_name()?;
    if name == OsStr::new(GIT_DIR_NAME) {
        return common_dir.parent().and_then(dir_name);
    }
    let name = name.to_string_lossy();
    let trimmed = name.strip_suffix(BARE_REPO_SUFFIX).unwrap_or(&name);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn dir_name(path: &Path) -> Option<String> {
    path.file_name().map(|n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_match_star_spanning_multiple_segments() {
        assert!(glob_matches("a*b*c", "a-x-b-y-c"));
        assert!(!glob_matches("a*b*c", "a-x-b-y"));
    }

    #[test]
    fn should_match_empty_text_only_with_stars() {
        assert!(glob_matches("*", ""));
        assert!(!glob_matches("?", ""));
    }

    #[test]
    fn should_take_main_repo_name_from_bare_common_dir() {
        assert_eq!(
            main_repo_name(Path::new("/srv/repos/api.git")).as_deref(),
            Some("api")
        );
        assert_eq!(
            main_repo_name(Path::new("/work/api/.git")).as_deref(),
            Some("api")
        );
    }
}
