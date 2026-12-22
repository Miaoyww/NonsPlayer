use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct TestDir(pub PathBuf);
impl TestDir {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "nons-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        assert!(self.0.is_absolute() && self.0.starts_with(std::env::temp_dir()));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Cross-platform loopback TCP listener for synchronous tests.
///
/// On Windows (Winsock2), accepted sockets inherit non-blocking mode from a
/// non-blocking listener, which causes `TcpStream::read` to fail spuriously
/// with `WouldBlock` (`WSAEWOULDBLOCK` / error 10035) even when a read timeout
/// is configured. `accept_blocking` resets accepted streams to blocking mode
/// and applies an explicit read timeout so tests behave identically across OSes.
pub struct LoopbackListener {
    listener: TcpListener,
}

impl LoopbackListener {
    pub fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        #[allow(clippy::disallowed_methods)]
        listener.set_nonblocking(true).unwrap();
        Self { listener }
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.listener.local_addr().unwrap()
    }

    pub fn accept_blocking(
        &self,
        accept_timeout: Duration,
        read_timeout: Duration,
        timeout_message: &str,
    ) -> TcpStream {
        let deadline = Instant::now() + accept_timeout;
        let stream = loop {
            match self.listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "{timeout_message}");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(read_timeout)).unwrap();
        stream
    }
}
