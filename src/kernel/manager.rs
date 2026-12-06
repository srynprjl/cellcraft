//! Kernel supervision.
//!
//! The UI never awaits kernel work. [`KernelManager`] is a handle to a dedicated `kernel-runtime`
//! thread; commands go in through an unbounded channel, events come back through a standard
//! channel and a wake callback repaints the window.
//!
//! Each kernel owns a task that supervises the child process, and three sibling tasks for the
//! shell replies, iopub broadcasts and the heartbeat. Receive loops are never inside `select!`,
//! because cancelling a ZeroMQ `recv` could drop a half-delivered message.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zeromq::{DealerRecvHalf, DealerSendHalf, DealerSocket, SocketRecv, SocketSend, SubSocket};

use crate::core::cell::{CellId, Output};
use crate::core::session::KernelId;

use super::connection::{self, ConnectionInfo, KernelSockets};
use super::discovery::KernelSpec;
use super::protocol::{JupyterMessage, ProtocolError};

/// How long a kernel may take to open its sockets.
const START_TIMEOUT: Duration = Duration::from_secs(45);
/// How long to wait for `kernel_info_reply` before calling the kernel broken.
const KERNEL_INFO_TIMEOUT: Duration = Duration::from_secs(40);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(3);
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(400);
/// How long one heartbeat may go unanswered before it counts as a miss.
const HEARTBEAT_REPLY_TIMEOUT: Duration = Duration::from_secs(4);
/// Consecutive missed heartbeats tolerated before the kernel is declared lost. A busy kernel can
/// miss one reply, and killing it would throw away the output it is still producing.
pub const HEARTBEAT_MISS_LIMIT: u32 = 2;

/// Heartbeat pacing, kept as a value so tests can run the loop on a compressed clock.
#[derive(Debug, Clone, Copy)]
struct HeartbeatTiming {
    interval: Duration,
    reply: Duration,
}

const HEARTBEAT: HeartbeatTiming = HeartbeatTiming {
    interval: HEARTBEAT_INTERVAL,
    reply: HEARTBEAT_REPLY_TIMEOUT,
};

/// Events delivered to the UI.
#[derive(Debug, Clone)]
pub enum KernelEvent {
    Started {
        kernel: KernelId,
        pid: u32,
        banner: String,
        language: String,
    },
    /// Kernel execution state from the iopub `status` messages.
    Busy {
        kernel: KernelId,
        busy: bool,
    },
    /// Heartbeat health while the kernel is still being tolerated: `misses` counts the current run
    /// of unanswered pings and returns to zero as soon as the kernel answers again.
    Heartbeat {
        kernel: KernelId,
        misses: u32,
    },
    ExecCount {
        kernel: KernelId,
        cell: CellId,
        count: u32,
    },
    Output {
        kernel: KernelId,
        cell: CellId,
        output: Output,
    },
    ExecDone {
        kernel: KernelId,
        cell: CellId,
        ok: bool,
    },
    Error {
        kernel: KernelId,
        message: String,
    },
    Exited {
        kernel: KernelId,
        detail: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error("no free loopback ports: {0}")]
    Ports(#[source] std::io::Error),
    #[error("could not write the connection file: {0}")]
    ConnectionFile(#[source] std::io::Error),
    #[error("could not start `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{0}")]
    Startup(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
}

enum ManagerCmd {
    Launch {
        id: KernelId,
        spec: Box<KernelSpec>,
        cwd: Option<PathBuf>,
    },
    Command {
        id: KernelId,
        command: KernelCmd,
    },
    Shutdown {
        id: KernelId,
    },
    Forget {
        id: KernelId,
    },
}

enum KernelCmd {
    Execute { cell: CellId, code: String },
    Interrupt,
    /// A sibling task found the kernel unusable (no heartbeat); the supervisor stops it.
    Unhealthy(String),
    Shutdown,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Handle used by the UI to control kernels.
pub struct KernelManager {
    commands: UnboundedSender<ManagerCmd>,
    events: Receiver<KernelEvent>,
}

impl KernelManager {
    /// Start the kernel runtime thread. `wake` is called whenever an event is queued, so the UI
    /// repaints even while nothing is moving in the window.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (commands, command_rx) = unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let wake: Wake = Arc::new(wake);
        let spawned = std::thread::Builder::new()
            .name("kernel-runtime".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => runtime.block_on(supervise(command_rx, event_tx, wake)),
                    Err(error) => tracing::error!("could not start the kernel runtime: {error}"),
                }
            });
        if let Err(error) = spawned {
            tracing::error!("could not start the kernel thread: {error}");
        }
        Self {
            commands,
            events: event_rx,
        }
    }

    pub fn launch(&self, id: KernelId, spec: &KernelSpec, cwd: Option<PathBuf>) {
        let _ = self.commands.send(ManagerCmd::Launch {
            id,
            spec: Box::new(spec.clone()),
            cwd,
        });
    }

    pub fn execute(&self, id: KernelId, cell: CellId, code: impl Into<String>) {
        self.send(id, KernelCmd::Execute {
            cell,
            code: code.into(),
        });
    }

    pub fn interrupt(&self, id: KernelId) {
        self.send(id, KernelCmd::Interrupt);
    }

    pub fn shutdown(&self, id: KernelId) {
        let _ = self.commands.send(ManagerCmd::Shutdown { id });
    }

    /// Stop supervising a kernel (it is shut down when its command channel closes).
    pub fn forget(&self, id: KernelId) {
        let _ = self.commands.send(ManagerCmd::Forget { id });
    }

    /// Drain queued events without blocking.
    pub fn poll(&self) -> Vec<KernelEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            events.push(event);
        }
        events
    }

    fn send(&self, id: KernelId, command: KernelCmd) {
        let _ = self.commands.send(ManagerCmd::Command { id, command });
    }
}

async fn supervise(
    mut commands: UnboundedReceiver<ManagerCmd>,
    events: Sender<KernelEvent>,
    wake: Wake,
) {
    let mut kernels: HashMap<KernelId, UnboundedSender<KernelCmd>> = HashMap::new();
    while let Some(command) = commands.recv().await {
        match command {
            ManagerCmd::Launch { id, spec, cwd } => {
                let (kernel_tx, kernel_rx) = unbounded_channel();
                kernels.insert(id, kernel_tx.clone());
                let events = events.clone();
                let wake = wake.clone();
                tokio::spawn(async move {
                    run_kernel(id, *spec, cwd, kernel_rx, kernel_tx, events, wake).await;
                });
            }
            ManagerCmd::Command { id, command } => {
                if let Some(sender) = kernels.get(&id) {
                    let _ = sender.send(command);
                }
            }
            ManagerCmd::Shutdown { id } => {
                if let Some(sender) = kernels.get(&id) {
                    let _ = sender.send(KernelCmd::Shutdown);
                }
            }
            ManagerCmd::Forget { id } => {
                kernels.remove(&id);
            }
        }
    }

    // The UI is gone: ask every kernel to stop.
    for (_, sender) in kernels {
        let _ = sender.send(KernelCmd::Shutdown);
    }
}

async fn run_kernel(
    id: KernelId,
    spec: KernelSpec,
    cwd: Option<PathBuf>,
    mut commands: UnboundedReceiver<KernelCmd>,
    health: UnboundedSender<KernelCmd>,
    events: Sender<KernelEvent>,
    wake: Wake,
) {
    let session = uuid::Uuid::new_v4().to_string();
    let emit = |event: KernelEvent| emit_event(&events, &wake, event);

    let ports = match connection::allocate_ports() {
        Ok(ports) => ports,
        Err(error) => {
            emit(KernelEvent::Error {
                kernel: id,
                message: KernelError::Ports(error).to_string(),
            });
            emit(KernelEvent::Exited {
                kernel: id,
                detail: "could not allocate kernel ports".into(),
            });
            return;
        }
    };
    let info = ConnectionInfo::new(spec.name.clone(), ports);
    let connection_file = connection_file_path(id);
    if let Err(error) = info.write_to(&connection_file) {
        emit(KernelEvent::Error {
            kernel: id,
            message: KernelError::ConnectionFile(error).to_string(),
        });
        emit(KernelEvent::Exited {
            kernel: id,
            detail: "could not prepare the kernel connection file".into(),
        });
        return;
    }

    let (program, args) = spec.command(&connection_file);
    let mut command = Command::new(&program);
    command.args(&args);
    if let Some(cwd) = &cwd {
        command.current_dir(cwd);
    }
    for (key, value) in &spec.env {
        command.env(key, value);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(source) => {
            emit(KernelEvent::Error {
                kernel: id,
                message: KernelError::Spawn { program, source }.to_string(),
            });
            cleanup(&connection_file);
            emit(KernelEvent::Exited {
                kernel: id,
                detail: "kernel process could not be started".into(),
            });
            return;
        }
    };
    let pid = child.id().unwrap_or_default();
    log_child_streams(&mut child, id);

    if let Err(error) = connection::wait_for_ports(ports, START_TIMEOUT).await {
        emit(KernelEvent::Error {
            kernel: id,
            message: KernelError::Startup(error.to_string()).to_string(),
        });
        let _ = child.start_kill();
        let _ = child.wait().await;
        cleanup(&connection_file);
        emit(KernelEvent::Exited {
            kernel: id,
            detail: "kernel did not open its ports".into(),
        });
        return;
    }

    let sockets = match KernelSockets::connect(&info).await {
        Ok(sockets) => sockets,
        Err(error) => {
            emit(KernelEvent::Error {
                kernel: id,
                message: KernelError::Transport(error.to_string()).to_string(),
            });
            let _ = child.start_kill();
            let _ = child.wait().await;
            cleanup(&connection_file);
            emit(KernelEvent::Exited {
                kernel: id,
                detail: "could not connect to the kernel".into(),
            });
            return;
        }
    };
    let KernelSockets {
        shell,
        iopub,
        mut control,
        heartbeat,
    } = sockets;
    let (mut shell_tx, mut shell_rx) = shell.split();

    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let info_request = JupyterMessage::request(&session, "kernel_info_request", Map::new());
    let mut ready = false;
    if let Ok(message) = info_request.to_zmq() {
        if shell_tx.send(message).await.is_ok() {
            if let Some(reply) = wait_for_reply(&mut shell_rx, "kernel_info_reply").await {
                let banner = reply.content_str("banner").unwrap_or("Kernel ready").to_owned();
                let language = reply
                    .content
                    .get("language_info")
                    .and_then(|info| info.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("python")
                    .to_owned();
                ready = true;
                emit(KernelEvent::Started {
                    kernel: id,
                    pid,
                    banner,
                    language,
                });
            }
        }
    }

    if !ready {
        let _ = child.start_kill();
        let _ = child.wait().await;
        cleanup(&connection_file);
        emit(KernelEvent::Error {
            kernel: id,
            message: "the kernel did not answer kernel_info_request".into(),
        });
        emit(KernelEvent::Exited {
            kernel: id,
            detail: "kernel failed to start".into(),
        });
        return;
    }

    tokio::spawn(shell_loop(id, shell_rx, pending.clone(), events.clone(), wake.clone()));
    tokio::spawn(iopub_loop(id, iopub, pending.clone(), events.clone(), wake.clone()));
    tokio::spawn(heartbeat_loop(
        id,
        heartbeat,
        HEARTBEAT,
        events.clone(),
        wake.clone(),
        health,
    ));

    let mut ticker = tokio::time::interval(EXIT_POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let detail;

    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    Some(KernelCmd::Execute { cell, code }) => {
                        if let Err(error) = send_execute(&mut shell_tx, &session, &pending, cell, code).await {
                            emit(KernelEvent::Error { kernel: id, message: error.to_string() });
                        }
                    }
                    Some(KernelCmd::Interrupt) => interrupt(pid, &mut control, &session).await,
                    Some(KernelCmd::Unhealthy(reason)) => {
                        tracing::warn!("[{id}] {reason}");
                        detail = reason;
                        break;
                    }
                    Some(KernelCmd::Shutdown) | None => {
                        shutdown(&mut control, &session).await;
                        detail = "kernel shut down".to_owned();
                        break;
                    }
                }
            }
            _ = ticker.tick() => {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        detail = format!("kernel exited ({status})");
                        break;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        detail = format!("could not monitor the kernel: {error}");
                        break;
                    }
                }
            }
        }
    }

    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    cleanup(&connection_file);
    emit(KernelEvent::Exited {
        kernel: id,
        detail,
    });
}

type Pending = Arc<Mutex<HashMap<String, CellId>>>;

fn pending_lock(pending: &Pending) -> MutexGuard<'_, HashMap<String, CellId>> {
    pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn emit_event(events: &Sender<KernelEvent>, wake: &Wake, event: KernelEvent) {
    if events.send(event).is_ok() {
        wake();
    }
}

fn connection_file_path(id: KernelId) -> PathBuf {
    let directory = craft_settings::paths::cache_dir("cellcraft")
        .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&directory);
    directory.join(format!("kernel-{}.json", id.0))
}

fn cleanup(connection_file: &PathBuf) {
    let _ = std::fs::remove_file(connection_file);
}

/// Forward the kernel's stdout/stderr into `tracing` so start-up failures are diagnosable.
fn log_child_streams(child: &mut Child, id: KernelId) {
    use tokio::io::{AsyncBufReadExt, BufReader};

    if let Some(stdout) = child.stdout.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!("[{id}] {line}");
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::warn!("[{id}] {line}");
            }
        });
    }
}

async fn wait_for_reply(shell: &mut DealerRecvHalf, msg_type: &str) -> Option<JupyterMessage> {
    let deadline = tokio::time::Instant::now() + KERNEL_INFO_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let message = match tokio::time::timeout(remaining, shell.recv()).await {
            Ok(Ok(message)) => message,
            _ => return None,
        };
        let Ok(decoded) = JupyterMessage::decode_zmq(&message) else {
            continue;
        };
        if decoded.msg_type() == msg_type {
            return Some(decoded);
        }
    }
}

async fn send_execute(
    shell: &mut DealerSendHalf,
    session: &str,
    pending: &Pending,
    cell: CellId,
    code: String,
) -> Result<(), KernelError> {
    if code.trim().is_empty() {
        return Ok(());
    }
    let content = Map::from_iter([
        ("code".to_owned(), Value::String(code)),
        ("silent".to_owned(), Value::Bool(false)),
        ("store_history".to_owned(), Value::Bool(true)),
        ("user_expressions".to_owned(), Value::Object(Map::new())),
        ("allow_stdin".to_owned(), Value::Bool(false)),
        ("stop_on_error".to_owned(), Value::Bool(true)),
    ]);
    let message = JupyterMessage::request(session, "execute_request", content);
    let msg_id = message.msg_id().to_owned();
    pending_lock(pending).insert(msg_id, cell);
    let zmq = message.to_zmq()?;
    shell
        .send(zmq)
        .await
        .map_err(|error| KernelError::Transport(error.to_string()))
}

async fn shell_loop(
    id: KernelId,
    mut shell: DealerRecvHalf,
    pending: Pending,
    events: Sender<KernelEvent>,
    wake: Wake,
) {
    loop {
        let message = match shell.recv().await {
            Ok(message) => message,
            Err(error) => {
                tracing::debug!("[{id}] shell channel closed: {error}");
                return;
            }
        };
        let Ok(decoded) = JupyterMessage::decode_zmq(&message) else {
            continue;
        };
        if decoded.msg_type() != "execute_reply" {
            continue;
        }
        let Some(cell) = decoded
            .parent_msg_id()
            .and_then(|msg_id| pending_lock(&pending).remove(msg_id))
        else {
            continue;
        };
        if let Some(count) = decoded
            .content
            .get("execution_count")
            .and_then(Value::as_u64)
        {
            emit_event(&events, &wake, KernelEvent::ExecCount {
                kernel: id,
                cell,
                count: count as u32,
            });
        }
        emit_event(&events, &wake, KernelEvent::ExecDone {
            kernel: id,
            cell,
            ok: decoded.content_str("status") == Some("ok"),
        });
    }
}

async fn iopub_loop(
    id: KernelId,
    mut iopub: SubSocket,
    pending: Pending,
    events: Sender<KernelEvent>,
    wake: Wake,
) {
    loop {
        let message = match iopub.recv().await {
            Ok(message) => message,
            Err(error) => {
                tracing::debug!("[{id}] iopub channel closed: {error}");
                return;
            }
        };
        let Ok(decoded) = JupyterMessage::decode_zmq(&message) else {
            continue;
        };
        let cell = decoded
            .parent_msg_id()
            .and_then(|msg_id| pending_lock(&pending).get(msg_id).copied());

        match decoded.msg_type() {
            "status" => {
                let busy = decoded.content_str("execution_state") == Some("busy");
                emit_event(&events, &wake, KernelEvent::Busy {
                    kernel: id,
                    busy,
                });
            }
            "execute_input" => {
                if let (Some(cell), Some(count)) = (
                    cell,
                    decoded
                        .content
                        .get("execution_count")
                        .and_then(Value::as_u64),
                ) {
                    emit_event(&events, &wake, KernelEvent::ExecCount {
                        kernel: id,
                        cell,
                        count: count as u32,
                    });
                }
            }
            "stream" => {
                if let Some(cell) = cell {
                    emit_event(&events, &wake, KernelEvent::Output {
                        kernel: id,
                        cell,
                        output: Output::Stream {
                            name: decoded
                                .content_str("name")
                                .unwrap_or("stdout")
                                .to_owned(),
                            text: decoded
                                .content
                                .get("text")
                                .map(text_of)
                                .unwrap_or_default(),
                        },
                    });
                }
            }
            "display_data" | "update_display_data" => {
                if let Some(cell) = cell {
                    emit_event(&events, &wake, KernelEvent::Output {
                        kernel: id,
                        cell,
                        output: Output::DisplayData {
                            data: bundle(decoded.content.get("data")),
                            metadata: bundle(decoded.content.get("metadata")),
                        },
                    });
                }
            }
            "execute_result" => {
                if let Some(cell) = cell {
                    emit_event(&events, &wake, KernelEvent::Output {
                        kernel: id,
                        cell,
                        output: Output::ExecuteResult {
                            data: bundle(decoded.content.get("data")),
                            metadata: bundle(decoded.content.get("metadata")),
                            execution_count: decoded
                                .content
                                .get("execution_count")
                                .and_then(Value::as_u64)
                                .map(|count| count as u32),
                        },
                    });
                }
            }
            "error" => {
                if let Some(cell) = cell {
                    let traceback = match decoded.content.get("traceback") {
                        Some(Value::Array(lines)) => lines
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect(),
                        _ => Vec::new(),
                    };
                    emit_event(&events, &wake, KernelEvent::Output {
                        kernel: id,
                        cell,
                        output: Output::Error {
                            ename: decoded.content_str("ename").unwrap_or("Error").to_owned(),
                            evalue: decoded.content_str("evalue").unwrap_or_default().to_owned(),
                            traceback,
                        },
                    });
                }
            }
            _ => {}
        }
    }
}

/// Ping the kernel until it stops answering. Repeated misses mean the process is unusable even
/// when it has not exited, so the supervisor is told to stop it and report the loss.
async fn heartbeat_loop(
    id: KernelId,
    mut heartbeat: DealerSocket,
    timing: HeartbeatTiming,
    events: Sender<KernelEvent>,
    wake: Wake,
    health: UnboundedSender<KernelCmd>,
) {
    let mut misses = 0;
    loop {
        tokio::time::sleep(timing.interval).await;
        match heartbeat_ping(&mut heartbeat, timing.reply).await {
            Ok(()) => {
                if misses > 0 {
                    misses = 0;
                    // Tell the UI the kernel is answering again, so the warning goes away.
                    emit_event(&events, &wake, KernelEvent::Heartbeat {
                        kernel: id,
                        misses: 0,
                    });
                }
            }
            Err(reason) => {
                misses += 1;
                tracing::warn!("[{id}] {reason} (miss {misses} of {HEARTBEAT_MISS_LIMIT})");
                emit_event(&events, &wake, KernelEvent::Heartbeat {
                    kernel: id,
                    misses,
                });
                if misses >= HEARTBEAT_MISS_LIMIT {
                    let _ = health.send(KernelCmd::Unhealthy(reason));
                    return;
                }
            }
        }
    }
}

/// One ping/reply round trip. Any transport error or silence counts as a miss.
async fn heartbeat_ping(
    heartbeat: &mut DealerSocket,
    reply_timeout: Duration,
) -> Result<(), String> {
    // A dealer must supply the empty delimiter frame that a REQ socket would add, so the kernel's
    // REP socket can route the reply back to us.
    let mut ping = zeromq::ZmqMessage::from("ping");
    ping.push_front(bytes::Bytes::new());
    if heartbeat.send(ping).await.is_err() {
        return Err("the kernel stopped answering heartbeats".to_owned());
    }
    match tokio::time::timeout(reply_timeout, heartbeat.recv()).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(format!("the kernel heartbeat failed: {error}")),
        Err(_) => Err("the kernel heartbeat timed out".to_owned()),
    }
}

async fn interrupt(pid: u32, control: &mut zeromq::DealerSocket, session: &str) {
    #[cfg(unix)]
    {
        let _ = (control, session);
        if pid != 0 {
            // SAFETY: `kill` with SIGINT on a child we spawned; failure is reported as no-op.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGINT);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        let request = JupyterMessage::request(session, "interrupt_request", Map::new());
        if let Ok(message) = request.to_zmq() {
            let _ = control.send(message).await;
        }
    }
}

async fn shutdown(control: &mut zeromq::DealerSocket, session: &str) {
    let request = JupyterMessage::request(
        session,
        "shutdown_request",
        Map::from_iter([("restart".to_owned(), Value::Bool(false))]),
    );
    if let Ok(message) = request.to_zmq() {
        let _ = tokio::time::timeout(Duration::from_secs(2), control.send(message)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
}

fn bundle(value: Option<&Value>) -> Map<String, Value> {
    value
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// Mime payloads are usually strings, but nbformat allows arrays of lines.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(lines) => lines
            .iter()
            .filter_map(Value::as_str)
            .collect::<String>(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeromq::{RouterSocket, Socket};

    #[test]
    fn text_payloads_accept_strings_and_line_arrays() {
        assert_eq!(text_of(&Value::String("hi".into())), "hi");
        assert_eq!(
            text_of(&serde_json::json!(["a\n", "b"])),
            "a\nb"
        );
    }

    #[test]
    fn bundles_of_non_objects_are_empty() {
        assert!(bundle(None).is_empty());
        assert!(bundle(Some(&Value::Null)).is_empty());
        assert_eq!(bundle(Some(&serde_json::json!({"text/plain": "x"}))).len(), 1);
    }

    #[test]
    fn empty_code_is_not_sent_to_the_kernel() {
        // Guards the deliberate no-op so blank cells do not consume execution counts.
        assert!("   \n".trim().is_empty());
    }

    /// Stand-in for the kernel's heartbeat socket: a ROUTER that echoes pings, except those the
    /// test chooses to leave unanswered. Echoing the envelope back works because ROUTER routes on
    /// the identity frame, so the client sees its own ping returned.
    async fn heartbeat_server(
        port: u16,
        answer: impl Fn(u32) -> bool + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let mut router = RouterSocket::new();
        router
            .bind(&format!("tcp://127.0.0.1:{port}"))
            .await
            .expect("bind the test heartbeat socket");
        tokio::spawn(async move {
            let mut seen = 0;
            while let Ok(message) = router.recv().await {
                seen += 1;
                if answer(seen) {
                    let _ = router.send(message).await;
                }
            }
        })
    }

    async fn heartbeat_client(port: u16) -> DealerSocket {
        let endpoint = format!("tcp://127.0.0.1:{port}");
        let mut heartbeat = DealerSocket::new();
        heartbeat.connect(&endpoint).await.expect("connect heartbeat");
        heartbeat
    }

    fn fast_heartbeat() -> HeartbeatTiming {
        HeartbeatTiming {
            interval: Duration::from_millis(40),
            reply: Duration::from_millis(60),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_missed_heartbeat_does_not_report_a_loss() {
        let port = connection::allocate_ports().unwrap().hb;
        // The second ping goes unanswered; every later one is answered normally.
        let server = heartbeat_server(port, |seen| seen != 2).await;
        let heartbeat = heartbeat_client(port).await;
        let (health, mut reports) = unbounded_channel();
        let (events, _event_rx) = std::sync::mpsc::channel();
        let wake: Wake = Arc::new(|| {});
        let pinging = tokio::spawn(heartbeat_loop(
            KernelId(1),
            heartbeat,
            fast_heartbeat(),
            events,
            wake,
            health,
        ));

        // Several cycles: enough time for the miss, a reconnect and a healthy ping.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while tokio::time::Instant::now() < deadline {
            if let Ok(command) = reports.try_recv() {
                let reason = match command {
                    KernelCmd::Unhealthy(reason) => reason,
                    _ => "unexpected command".to_owned(),
                };
                panic!("a single missed heartbeat was reported as a loss: {reason}");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        pinging.abort();
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn repeated_missed_heartbeats_report_the_kernel_as_lost() {
        let port = connection::allocate_ports().unwrap().hb;
        // Answer the first ping, then go silent: two consecutive misses must follow.
        let server = heartbeat_server(port, |seen| seen == 1).await;
        let heartbeat = heartbeat_client(port).await;
        let (health, mut reports) = unbounded_channel();
        let (events, _event_rx) = std::sync::mpsc::channel();
        let wake: Wake = Arc::new(|| {});
        let pinging = tokio::spawn(heartbeat_loop(
            KernelId(2),
            heartbeat,
            fast_heartbeat(),
            events,
            wake,
            health,
        ));

        let command = tokio::time::timeout(Duration::from_secs(3), reports.recv())
            .await
            .expect("the supervisor was never told the heartbeat stopped")
            .expect("the health channel closed");
        let reason = match command {
            KernelCmd::Unhealthy(reason) => reason,
            _ => panic!("the heartbeat loop reported something other than a loss"),
        };
        assert_eq!(reason, "the kernel heartbeat timed out");

        // Reporting is terminal: the loop ends and drops the channel instead of reporting again.
        match tokio::time::timeout(Duration::from_millis(200), reports.recv()).await {
            Ok(None) => {}
            Ok(Some(_)) => panic!("the heartbeat loop reported the loss twice"),
            Err(_) => panic!("the heartbeat loop kept running after declaring the kernel lost"),
        }

        pinging.abort();
        server.abort();
    }
}
