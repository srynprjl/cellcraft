//! End-to-end kernel check: launch the managed Python kernel and run real code through the
//! Jupyter ZeroMQ protocol, asserting that stdout, results and tracebacks arrive.
//!
//! The test skips itself when CellCraft's managed virtualenv is not installed, so a machine
//! without a Python kernel does not report a false failure.

use std::time::{Duration, Instant};

use cellcraft::core::cell::{CellId, Output};
use cellcraft::core::session::KernelId;
use cellcraft::kernel::discovery::{discover, managed_venv_dir, venv_python};
use cellcraft::kernel::{KernelEvent, KernelManager};

fn managed_kernel() -> Option<cellcraft::kernel::KernelSpec> {
    let venv = managed_venv_dir()?;
    let python = venv_python(&venv);
    if !python.is_file() {
        return None;
    }
    discover()
        .specs
        .into_iter()
        .find(|spec| spec.name == "cellcraft-python")
}

#[test]
fn kernel_runs_code_and_reports_errors() {
    let Some(spec) = managed_kernel() else {
        eprintln!("skipping: no managed Python kernel (use Kernel -> Install Python Kernel)");
        return;
    };

    let manager = KernelManager::new(|| {});
    let kernel = KernelId(900);
    let cwd = std::env::temp_dir();
    manager.launch(kernel, &spec, Some(cwd));

    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut started = false;

    while Instant::now() < deadline && !started {
        for event in manager.poll() {
            if matches!(
                event,
                KernelEvent::Started { kernel: id, .. } if id == kernel
            ) {
                started = true;
            }
            events.push(format!("{event:?}"));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        started,
        "the kernel did not start; events: {}",
        events.join("\n")
    );

    // 1. stdout and an executed result.
    let ok_cell: CellId = 1;
    manager.execute(kernel, ok_cell, "print('cellcraft says hi')\n40 + 2");

    let mut stdout = String::new();
    let mut result = String::new();
    let mut ok_done = false;
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && !(ok_done && !stdout.is_empty() && !result.is_empty()) {
        for event in manager.poll() {
            match &event {
                KernelEvent::Output {
                    cell,
                    output: Output::Stream { text, .. },
                    ..
                } if *cell == ok_cell => stdout.push_str(text),
                KernelEvent::Output {
                    cell,
                    output: Output::ExecuteResult { data, .. },
                    ..
                } if *cell == ok_cell => {
                    if let Some(serde_json::Value::String(text)) = data.get("text/plain") {
                        result = text.clone();
                    }
                }
                KernelEvent::ExecDone { cell, ok, .. } if *cell == ok_cell => ok_done = *ok,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(ok_done, "the cell never finished");
    assert_eq!(stdout.trim(), "cellcraft says hi", "stdout was {stdout:?}");
    assert_eq!(result.trim(), "42", "result was {result:?}");

    // 2. an exception arrives as an error output and marks the cell failed.
    let error_cell: CellId = 2;
    manager.execute(kernel, error_cell, "1 / 0");
    let mut failed = false;
    let mut error_text = String::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && !failed {
        for event in manager.poll() {
            match &event {
                KernelEvent::Output {
                    cell,
                    output: Output::Error { ename, .. },
                    ..
                } if *cell == error_cell => error_text = ename.clone(),
                KernelEvent::ExecDone { cell, ok, .. } if *cell == error_cell => failed = !*ok,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(failed, "the error cell was reported as successful");
    assert_eq!(error_text, "ZeroDivisionError");

    // 3. the kernel is still alive and keeps its state after the exception.
    let state_cell: CellId = 3;
    manager.execute(kernel, state_cell, "x = 7");
    let mut state_done = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && !state_done {
        for event in manager.poll() {
            if let KernelEvent::ExecDone { cell, ok, .. } = event {
                if cell == state_cell {
                    state_done = ok;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(state_done, "the kernel stopped answering after an exception");

    manager.shutdown(kernel);
}

/// A kernel that stops answering heartbeats while its process is still alive must be reported as
/// lost (and killed) after repeated misses, not on the first one.
#[test]
fn a_silent_but_running_kernel_is_reported_as_lost() {
    let Some(spec) = managed_kernel() else {
        eprintln!("skipping: no managed Python kernel (use Kernel -> Install Python Kernel)");
        return;
    };

    let manager = KernelManager::new(|| {});
    let kernel = KernelId(901);
    manager.launch(kernel, &spec, Some(std::env::temp_dir()));

    let mut started = false;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline && !started {
        for event in manager.poll() {
            if matches!(event, KernelEvent::Started { kernel: id, .. } if id == kernel) {
                started = true;
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(started, "the kernel did not start");

    // Freeze every thread of the kernel, heartbeat thread included, without letting it exit:
    // the execute call never returns, so only the heartbeat can notice the kernel is gone.
    let frozen_cell: CellId = 1;
    manager.execute(
        kernel,
        frozen_cell,
        "import os, signal\nos.kill(os.getpid(), signal.SIGSTOP)",
    );

    let mut detail = None;
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && detail.is_none() {
        for event in manager.poll() {
            if let KernelEvent::Exited { detail: reported, .. } = event {
                detail = Some(reported);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let detail = detail.expect("the supervisor never reported the frozen kernel as lost");
    assert!(
        detail.contains("heartbeat"),
        "the kernel was not reported through the heartbeat path: {detail}"
    );

    manager.shutdown(kernel);
}
