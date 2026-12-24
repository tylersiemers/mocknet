//! `mocknet-server check-profiles`: may these profiles go into the repository?

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use mocknet_core::{check_contribution, check_update};

/// Takes the profiles folder and, to compare it with, the published one.
pub fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let folder = args.next().unwrap_or_else(|| "profiles".into());
    let published = args.next();
    if args.next().is_some() {
        eprintln!("usage: mocknet-server check-profiles [FOLDER [PUBLISHED_FOLDER]]");
        return ExitCode::FAILURE;
    }
    match check(folder.as_ref(), published.as_ref().map(Path::new)) {
        Ok(count) => {
            println!("{count} profiles checked, no problems found");
            ExitCode::SUCCESS
        }
        Err(problems) => {
            for problem in problems {
                eprintln!("- {problem}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Returns the number of profiles, or what is wrong with them.
fn check(folder: &Path, published: Option<&Path>) -> Result<usize, Vec<String>> {
    let (files, others) = read(folder)?;
    let mut problems: Vec<String> = others
        .iter()
        .map(|name| {
            format!("{name}: only .yaml files belong here; MockNet does not load anything else")
        })
        .collect();
    if files.is_empty() {
        problems.push(format!("there are no profiles in {}", folder.display()));
    }
    problems.extend(check_contribution(&files));
    if let Some(published) = published {
        problems.extend(check_update(&files, &read(published)?.0));
    }
    if problems.is_empty() {
        Ok(files.len())
    } else {
        Err(problems)
    }
}

type Files = Vec<(String, String)>;

/// The profiles in a folder with their file names, and the names of whatever
/// else is there.
fn read(folder: &Path) -> Result<(Files, Vec<String>), Vec<String>> {
    let failed = |path: &Path, e| vec![format!("cannot read {}: {e}", path.display())];
    let (mut files, mut others) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(folder).map_err(|e| failed(folder, e))? {
        let path = entry.map_err(|e| failed(folder, e))?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') {
            continue; // such as .DS_Store
        }
        if path.is_dir() || !name.ends_with(".yaml") {
            others.push(name.into_owned());
            continue;
        }
        let yaml = std::fs::read_to_string(&path).map_err(|e| failed(&path, e))?;
        files.push((name.into_owned(), yaml));
    }
    files.sort();
    others.sort();
    Ok((files, others))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repositorys_profiles_follow_its_rules() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles");
        assert!(check(&folder, Some(&folder)).unwrap() >= 4);
    }
}
