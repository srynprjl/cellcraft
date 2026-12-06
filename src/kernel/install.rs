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
