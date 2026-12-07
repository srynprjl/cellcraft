//! Finding runnable Jupyter kernels.
//!
//! Discovery reads standard `kernels` directories (which also makes conda/pyenv virtualenv kernels
//! visible), then CellCraft's own managed virtualenv, then any Python interpreter on `PATH` that can
//! `import ipykernel`. The last step is what makes a plain Python installation usable without the
//! user first running `ipython kernel install`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

#[derive(Debug, serde::Deserialize)]
struct KernelJson {
    argv: Vec<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
}

/// A launchable kernel backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelSpec {
    pub name: String,
    pub display_name: String,
    pub language: String,
    /// argv template; `{connection_file}` is replaced with the real path.
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Directory holding `kernel.json`, used for informational display.
    pub resource_dir: Option<PathBuf>,
    /// True when CellCraft created the interpreter itself (managed venv).
    pub managed: bool,
}

impl KernelSpec {
    /// Program plus arguments, with the connection file substituted.
    pub fn command(&self, connection_file: &Path) -> (String, Vec<String>) {
        let connection = connection_file.display().to_string();
        let mut argv = self.argv.clone();
        let mut replaced = false;
        for argument in &mut argv {
            if argument.contains("{connection_file}") {
                *argument = argument.replace("{connection_file}", &connection);
                replaced = true;
            }
        }
        if !replaced {
            argv.push("-f".to_owned());
            argv.push(connection);
        }
        let program = argv.first().cloned().unwrap_or_default();
        (program, argv.into_iter().skip(1).collect())
    }

    pub fn matches_language(&self, language: &str) -> bool {
        self.language.eq_ignore_ascii_case(language)
    }
}

/// Result of a discovery pass, with notes the UI can show (e.g. how to install a kernel).
#[derive(Debug, Default, Clone)]
pub struct Discovery {
    pub specs: Vec<KernelSpec>,
    pub notes: Vec<String>,
}

/// Directory of CellCraft's managed Python virtualenv, created by the install action.
pub fn managed_venv_dir() -> Option<PathBuf> {
    craft_settings::paths::data_dir("cellcraft").map(|dir| dir.join("python-venv"))
}

/// Python executable inside a virtualenv for the current platform.
pub fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

/// Directories that may contain kernelspecs, highest priority first.
pub fn kernelspec_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(paths) = std::env::var_os("JUPYTER_PATH") {
        let separator = if cfg!(windows) { ';' } else { ':' };
        for entry in std::env::split_paths(&paths) {
            dirs.push(entry.join("kernels"));
        }
        let _ = separator;
    }
    if let Some(data) = craft_settings::paths::data_dir("jupyter") {
        dirs.push(data.join("kernels"));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/share/jupyter/kernels"));
        dirs.push(home.join("Library/Jupyter/kernels"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        dirs.push(appdata.join("jupyter/kernels"));
    }
    dirs.push(PathBuf::from("/usr/local/share/jupyter/kernels"));
    dirs.push(PathBuf::from("/usr/share/jupyter/kernels"));
    dirs
}

/// Run a discovery pass. Blocking (filesystem + subprocess probes): call it off the UI thread.
pub fn discover() -> Discovery {
    let mut discovery = Discovery::default();

    for directory in kernelspec_dirs() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        let mut names: Vec<PathBuf> = entries.filter_map(Result::ok).map(|entry| entry.path()).collect();
        names.sort();
        for path in names {
            let spec_file = path.join("kernel.json");
            if !spec_file.is_file() {
                continue;
            }
            match parse_spec(&path) {
                Some(spec) => {
                    if !discovery.specs.iter().any(|existing| existing.name == spec.name) {
                        discovery.specs.push(spec);
                    }
                }
                None => discovery.notes.push(format!(
                    "Skipped unreadable kernelspec at {}",
                    spec_file.display()
                )),
            }
        }
    }

    if let Some(venv) = managed_venv_dir() {
        let python = venv_python(&venv);
        if python.is_file() && python_has_ipykernel(&python) {
            let spec = python_kernel_spec(&python, "cellcraft-python", "Python (CellCraft)", true);
            if !discovery.specs.iter().any(|existing| existing.name == spec.name) {
                discovery.specs.push(spec);
            }
        }
    }

    for candidate in path_python_candidates() {
        if !python_has_ipykernel(&candidate) {
            continue;
        }
        let name = format!(
            "python3-{}",
            candidate
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "kernel".into())
        );
        if discovery.specs.iter().any(|existing| existing.name == name) {
            continue;
        }
        let display = format!("Python 3 ({})", candidate.display());
        let spec = python_kernel_spec(&candidate, &name, &display, false);
        if !discovery.specs.iter().any(|existing| existing.name == spec.name) {
            discovery.specs.push(spec);
        }
    }

    if discovery.specs.is_empty() {
        discovery.notes.push(
            "No Python kernel found. Use Kernel → Install Python Kernel to create one.".to_owned(),
        );
    }
    discovery
}

fn parse_spec(directory: &Path) -> Option<KernelSpec> {
    let bytes = std::fs::read(directory.join("kernel.json")).ok()?;
    let parsed: KernelJson = serde_json::from_slice(&bytes).ok()?;
    if parsed.argv.is_empty() {
        return None;
    }
    let name = directory.file_name()?.to_string_lossy().into_owned();
    Some(KernelSpec {
        display_name: parsed.display_name.unwrap_or_else(|| name.clone()),
        language: parsed.language.unwrap_or_else(|| "python".to_owned()),
        argv: parsed.argv,
        env: parsed.env.unwrap_or_default(),
        resource_dir: Some(directory.to_path_buf()),
        managed: false,
        name,
    })
}

/// Build a kernelspec for a Python interpreter that has `ipykernel` installed.
pub fn python_kernel_spec(
    python: &Path,
    name: &str,
    display_name: &str,
    managed: bool,
) -> KernelSpec {
    KernelSpec {
        name: name.to_owned(),
        display_name: display_name.to_owned(),
        language: "python".to_owned(),
        argv: vec![
            python.display().to_string(),
            "-m".to_owned(),
            "ipykernel_launcher".to_owned(),
            "-f".to_owned(),
            "{connection_file}".to_owned(),
        ],
        env: BTreeMap::new(),
        resource_dir: None,
        managed,
    }
}

/// A project's own virtualenv, found next to the notebook (or folder) or in one of its parents.
///
/// Opening a notebook or a folder adopts this environment, so a project that keeps its dependencies
/// in `.venv` runs with them instead of with CellCraft's managed Python.
pub fn project_venv(start: &Path) -> Option<PathBuf> {
    let start = if start.is_dir() {
        start
    } else {
        start.parent()?
    };
    for directory in start.ancestors().take(6) {
        for name in [".venv", "venv", "env"] {
            let candidate = directory.join(name);
            if venv_python(&candidate).is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Kernel spec that runs inside a project virtualenv.
///
/// The name carries a hash of the path so two projects with different `.venv`s can be open at once.
pub fn project_kernel_spec(venv: &Path) -> KernelSpec {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    venv.hash(&mut hasher);
    let name = format!("project-venv-{:08x}", hasher.finish() as u32);
    let project = venv
        .parent()
        .and_then(|directory| directory.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_owned());
    python_kernel_spec(
        &venv_python(venv),
        &name,
        &format!("Python ({project} venv)"),
        false,
    )
}

/// True when `python` can import `ipykernel`, i.e. it can host a kernel.
pub fn python_has_ipykernel(python: &Path) -> bool {
    if !python.is_file() {
        return false;
    }
    let mut command = std::process::Command::new(python);
    command
        .arg("-c")
        .arg("import ipykernel")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            // Wait briefly so a hung interpreter cannot stall discovery.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => return status.success(),
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Ok(None) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return false;
                    }
                    Err(_) => return false,
                }
            }
        }
        Err(_) => false,
    }
}

fn path_python_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            for name in ["python3", "python"] {
                let candidate = directory.join(name);
                if candidate.is_file() && !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
    }
    candidates.truncate(6);
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_file_placeholder_is_substituted() {
        let spec = python_kernel_spec(
            Path::new("/usr/bin/python3"),
            "python3",
            "Python 3",
            false,
        );
        let (program, args) = spec.command(Path::new("/tmp/kernel-1.json"));
        assert_eq!(program, "/usr/bin/python3");
        assert_eq!(args[0], "-m");
        assert_eq!(args[1], "ipykernel_launcher");
        assert_eq!(args[3], "/tmp/kernel-1.json");
    }

    #[test]
    fn argv_without_placeholder_appends_one() {
        let spec = KernelSpec {
            name: "x".into(),
            display_name: "X".into(),
            language: "python".into(),
            argv: vec!["kernel-binary".into()],
            env: BTreeMap::new(),
            resource_dir: None,
            managed: false,
        };
        let (program, args) = spec.command(Path::new("/tmp/c.json"));
        assert_eq!(program, "kernel-binary");
        assert_eq!(args, vec!["-f", "/tmp/c.json"]);
    }

    #[test]
    fn venv_python_path_is_platform_shaped() {
        let path = venv_python(Path::new("/data/python-venv"));
        if cfg!(windows) {
            assert!(path.ends_with("python.exe"));
        } else {
            assert!(path.ends_with("bin/python"));
        }
    }

    #[test]
    fn a_project_venv_is_found_next_to_the_notebook_and_above_it() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("analysis");
        std::fs::create_dir_all(project.join("notebooks")).unwrap();
        assert_eq!(project_venv(&project), None);

        let venv = project.join(".venv");
        std::fs::create_dir_all(venv.join("bin")).unwrap();
        std::fs::write(venv.join("bin/python"), "").unwrap();
        let python = venv_python(&venv);
        if !python.is_file() {
            // Windows builds look for Scripts/python.exe; create that layout instead.
            std::fs::create_dir_all(venv.join("Scripts")).unwrap();
            std::fs::write(venv.join("Scripts/python.exe"), "").unwrap();
        }
        assert_eq!(project_venv(&project), Some(venv.clone()));
        // A notebook in a subfolder finds the project venv by walking up.
        assert_eq!(project_venv(&project.join("notebooks")), Some(venv.clone()));

        let spec = project_kernel_spec(&venv);
        assert!(spec.name.starts_with("project-venv-"));
        assert!(spec.display_name.contains("analysis"));
        assert_eq!(spec.command(Path::new("/tmp/c.json")).0, venv_python(&venv).display().to_string());
    }

    #[test]
    fn kernelspec_dirs_include_standard_locations() {
        let dirs = kernelspec_dirs();
        assert!(dirs.iter().any(|dir| dir.ends_with("jupyter/kernels")));
    }
}
