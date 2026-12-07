//! Installing a Python kernel without touching the system interpreter.
//!
//! CellCraft creates its own virtualenv under the platform data directory and installs
//! `ipykernel` into it. Nothing is written to the user's Python installation, no elevation is
//! required, and the managed interpreter becomes visible to discovery as `cellcraft-python`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};

use super::discovery::{managed_venv_dir, venv_python};

/// Progress of an install run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallEvent {
    Status(String),
    Finished(Result<PathBuf, String>),
}

/// Spawn the installer on a worker thread and report progress through the returned channel.
pub fn install_python_kernel() -> Receiver<InstallEvent> {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("kernel-installer".into())
        .spawn(move || run_install(tx));
    if let Err(error) = spawned {
        // The receiver stays empty, so the UI keeps its "not installed" state with a message.
        tracing::error!("could not start the kernel installer: {error}");
    }
    rx
}

fn run_install(tx: Sender<InstallEvent>) {
    let Some(venv) = managed_venv_dir() else {
        let _ = tx.send(InstallEvent::Finished(Err(
            "the platform data directory is unavailable".to_owned(),
        )));
        return;
    };
    let python = venv_python(&venv);

    if !python.is_file() {
        let Some(base) = find_base_python() else {
            let _ = tx.send(InstallEvent::Finished(Err(
                "no python3 interpreter was found on PATH".to_owned(),
            )));
            return;
        };
        let _ = tx.send(InstallEvent::Status(format!(
            "Creating virtual environment in {}",
            venv.display()
        )));
        if let Err(error) = run_command(&base, &["-m", "venv"], &venv.to_string_lossy(), &venv, &tx) {
            let _ = tx.send(InstallEvent::Finished(Err(error)));
            return;
        }
    }

    let _ = tx.send(InstallEvent::Status(
        "Installing ipykernel into the CellCraft environment".to_owned(),
    ));
    match run_pip_install(&python, &tx) {
        Ok(()) => {
            let _ = tx.send(InstallEvent::Finished(Ok(python)));
        }
        Err(error) => {
            let _ = tx.send(InstallEvent::Finished(Err(error)));
        }
    }
}

/// Create the venv: `python -m venv <dir>` (arguments are passed explicitly, not via a shell).
fn run_command(
    python: &std::path::Path,
    args: &[&str],
    venv_argument: &str,
    _venv: &std::path::Path,
    tx: &Sender<InstallEvent>,
) -> Result<(), String> {
    let output = Command::new(python)
        .args(args)
        .arg(venv_argument)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run {}: {error}", python.display()))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = tx.send(InstallEvent::Status(format!(
            "venv failed: {}",
            crate::utils::truncate(stderr.trim(), 200)
        )));
        Err(format!("could not create the virtualenv: {}", stderr.trim()))
    }
}

fn run_pip_install(python: &std::path::Path, tx: &Sender<InstallEvent>) -> Result<(), String> {
    let output = Command::new(python)
        .args(["-m", "pip", "install", "--disable-pip-version-check", "ipykernel"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run pip: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(last) = stdout.lines().rev().find(|line| !line.trim().is_empty()) {
        let _ = tx.send(InstallEvent::Status(crate::utils::truncate(last.trim(), 160)));
    }
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "pip install failed: {}",
            crate::utils::truncate(stderr.trim(), 400)
        ))
    }
}

fn find_base_python() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        for name in ["python3", "python"] {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Split the text typed into the "Install packages" dialog into pip requirements.
///
/// Whitespace and commas separate the packages. A token starting with `-` is refused: the command
/// line is fixed apart from the requirements, so pip options cannot be smuggled through the field.
pub fn parse_requirements(input: &str) -> Result<Vec<String>, String> {
    let mut specs = Vec::new();
    for token in input.split(|ch: char| ch.is_whitespace() || ch == ',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if token.starts_with('-') {
            return Err(format!(
                "{token:?} looks like a pip option; enter package names only"
            ));
        }
        specs.push(token.to_owned());
    }
    if specs.is_empty() {
        return Err("enter at least one package name".to_owned());
    }
    Ok(specs)
}

/// Install extra packages with `python`'s pip.
///
/// `python` is the interpreter of the environment the notebook runs in — a project's `.venv` or
/// CellCraft's managed one. `None` means the managed virtualenv, which has to be installed first;
/// the system interpreter is never touched.
pub fn install_packages(python: Option<PathBuf>, specs: Vec<String>) -> Receiver<InstallEvent> {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("package-installer".into())
        .spawn(move || run_package_install(tx, python, specs));
    if let Err(error) = spawned {
        tracing::error!("could not start the package installer: {error}");
    }
    rx
}

fn run_package_install(tx: Sender<InstallEvent>, python: Option<PathBuf>, specs: Vec<String>) {
    let python = match python {
        Some(python) => {
            if !python.is_file() {
                let _ = tx.send(InstallEvent::Finished(Err(format!(
                    "the interpreter {} does not exist",
                    python.display()
                ))));
                return;
            }
            python
        }
        None => {
            let Some(venv) = managed_venv_dir() else {
                let _ = tx.send(InstallEvent::Finished(Err(
                    "the platform data directory is unavailable".to_owned(),
                )));
                return;
            };
            let python = venv_python(&venv);
            if !python.is_file() {
                let _ = tx.send(InstallEvent::Finished(Err(format!(
                    "CellCraft's Python environment does not exist yet. Install the Python kernel \
                     first (expected at {}).",
                    venv.display()
                ))));
                return;
            }
            python
        }
    };
    let _ = tx.send(InstallEvent::Status(format!(
        "Installing {}…",
        specs.join(" ")
    )));
    match pip_install(&python, &specs, &tx) {
        Ok(()) => {
            let _ = tx.send(InstallEvent::Finished(Ok(python)));
        }
        Err(error) => {
            let _ = tx.send(InstallEvent::Finished(Err(error)));
        }
    }
}

/// Run pip in the managed environment, reporting each output line so a long install shows
/// progress instead of going quiet.
fn pip_install(
    python: &std::path::Path,
    specs: &[String],
    tx: &Sender<InstallEvent>,
) -> Result<(), String> {
    use std::io::{BufRead, Read};

    let mut child = Command::new(python)
        .args([
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
        ])
        .args(specs)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not run pip: {error}"))?;

    // Drain stderr on its own thread: two pipes have to be read concurrently or pip can block.
    let errors = child.stderr.take().map(|pipe| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::BufReader::new(pipe).read_to_string(&mut text);
            text
        })
    });

    if let Some(stdout) = child.stdout.take() {
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            let line = line.trim();
            if !line.is_empty() {
                let _ = tx.send(InstallEvent::Status(crate::utils::truncate(line, 160)));
            }
        }
    }

    let status = child
        .wait()
        .map_err(|error| format!("pip did not finish: {error}"))?;
    let errors = errors
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "pip install failed: {}",
            crate::utils::truncate(errors.trim(), 400)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::parse_requirements;

    #[test]
    fn requirements_are_split_on_spaces_and_commas() {
        assert_eq!(
            parse_requirements("pandas seaborn").unwrap(),
            vec!["pandas".to_owned(), "seaborn".to_owned()]
        );
        assert_eq!(
            parse_requirements(" numpy , scikit-learn>=1.3 ").unwrap(),
            vec!["numpy".to_owned(), "scikit-learn>=1.3".to_owned()]
        );
        assert_eq!(
            parse_requirements("a,,  b").unwrap(),
            vec!["a".to_owned(), "b".to_owned()]
        );
    }

    #[test]
    fn empty_and_option_like_input_is_rejected() {
        assert!(parse_requirements("   ").is_err());
        assert!(parse_requirements(",").is_err());
        assert!(parse_requirements("numpy --index-url http://example.com").is_err());
        assert!(parse_requirements("-r requirements.txt").is_err());
    }
}
