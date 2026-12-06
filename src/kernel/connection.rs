//! Kernel transport: loopback ports, the Jupyter connection file and ZeroMQ sockets.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use zeromq::{DealerSocket, Socket, SubSocket};

/// The five ports a Jupyter kernel needs.
#[derive(Debug, Clone, Copy)]
pub struct Ports {
    pub shell: u16,
    pub iopub: u16,
    pub stdin: u16,
    pub control: u16,
    pub hb: u16,
}

impl Ports {
    pub fn all(&self) -> [u16; 5] {
        [self.shell, self.iopub, self.stdin, self.control, self.hb]
    }
}

/// Reserve five free loopback ports.
///
/// The listeners are held until all five are allocated (so no port can be handed out twice), then
/// released for the kernel to bind. Another process could still take one in the gap; that race is
/// inherent to this API and surfaces as a clear start-up error the user can retry.
pub fn allocate_ports() -> std::io::Result<Ports> {
    let listeners = (0..5)
        .map(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut ports = Vec::with_capacity(5);
    for listener in &listeners {
        ports.push(listener.local_addr()?.port());
    }
    drop(listeners);
    Ok(Ports {
        shell: ports[0],
        iopub: ports[1],
        stdin: ports[2],
        control: ports[3],
        hb: ports[4],
    })
}

/// Contents of the `kernel-*.json` connection file handed to the kernel process.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectionInfo {
    pub shell_port: u16,
    pub iopub_port: u16,
    pub stdin_port: u16,
    pub control_port: u16,
    pub hb_port: u16,
    pub ip: String,
    /// Empty key: the session is authenticated by process ownership and loopback binding.
    pub key: String,
    pub transport: String,
    pub signature_scheme: String,
    pub kernel_name: String,
}

impl ConnectionInfo {
    pub fn new(kernel_name: impl Into<String>, ports: Ports) -> Self {
        Self {
            shell_port: ports.shell,
            iopub_port: ports.iopub,
            stdin_port: ports.stdin,
            control_port: ports.control,
            hb_port: ports.hb,
            ip: Ipv4Addr::LOCALHOST.to_string(),
            key: String::new(),
            transport: "tcp".to_owned(),
            signature_scheme: "hmac-sha256".to_owned(),
            kernel_name: kernel_name.into(),
        }
    }

    pub fn ports(&self) -> Ports {
        Ports {
            shell: self.shell_port,
            iopub: self.iopub_port,
            stdin: self.stdin_port,
            control: self.control_port,
            hb: self.hb_port,
        }
    }

    pub fn endpoint(&self, port: u16) -> String {
        format!("{}://{}:{}", self.transport, self.ip, port)
    }

    pub fn write_to(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self)?;
        crate::storage::atomic_write(path, &json)
    }
}

/// Connected sockets for one kernel. The `stdin` channel is not connected: CellCraft does not yet
/// support `input()` prompts, and refusing to connect keeps the kernel from blocking on it.
pub struct KernelSockets {
    pub shell: DealerSocket,
    pub iopub: SubSocket,
    pub control: DealerSocket,
    /// A dealer, not the REQ socket Jupyter clients use: a REQ socket cannot send again until the
    /// previous reply arrives, so one missed heartbeat would make every later probe fail.
    pub heartbeat: DealerSocket,
}

impl KernelSockets {
    pub async fn connect(info: &ConnectionInfo) -> Result<Self, zeromq::ZmqError> {
        let mut shell = DealerSocket::new();
        shell.connect(&info.endpoint(info.shell_port)).await?;

        let mut iopub = SubSocket::new();
        iopub.connect(&info.endpoint(info.iopub_port)).await?;
        iopub.subscribe("").await?;

        let mut control = DealerSocket::new();
        control.connect(&info.endpoint(info.control_port)).await?;

        let mut heartbeat = DealerSocket::new();
        heartbeat.connect(&info.endpoint(info.hb_port)).await?;

        Ok(Self {
            shell,
            iopub,
            control,
            heartbeat,
        })
    }
}

/// Wait until every kernel port accepts TCP connections, so ZeroMQ `connect` cannot queue
/// messages against a socket the kernel has not bound yet.
pub async fn wait_for_ports(ports: Ports, timeout: Duration) -> std::io::Result<()> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let pending: Vec<u16> = ports
            .all()
            .into_iter()
            .filter(|port| {
                let address = SocketAddr::from((Ipv4Addr::LOCALHOST, *port));
                TcpStream::connect_timeout(&address, Duration::from_millis(150)).is_err()
            })
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("kernel did not open ports {pending:?} in time"),
            ));
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocated_ports_are_distinct_and_free() {
        let ports = allocate_ports().expect("ports");
        let mut all = ports.all().to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 5);
        assert!(all.iter().all(|port| *port > 1024));
    }

    #[test]
    fn connection_file_is_jupyter_shaped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.json");
        let ports = Ports {
            shell: 1,
            iopub: 2,
            stdin: 3,
            control: 4,
            hb: 5,
        };
        let info = ConnectionInfo::new("python3", ports);
        info.write_to(&path).unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["shell_port"], 1);
        assert_eq!(value["transport"], "tcp");
        assert_eq!(value["ip"], "127.0.0.1");
        assert_eq!(value["kernel_name"], "python3");
        assert_eq!(info.endpoint(4242), "tcp://127.0.0.1:4242");
    }
}
