//! The connection between LoAgent and a backend, named by the path in `LOAGENT_APP_SOCKET`.
//!
//! On Unix it is a Unix socket at that path, which only this user may connect to. Windows has
//! no stable Unix sockets in the standard library or in tokio, so there the backend listens on
//! a loopback TCP port and the file at the path says where: one line, `<port> <token>`. The
//! file sits in LoAgent's run directory (inside the user's profile, so other users cannot read
//! it), and whoever connects sends the token as its first line; a connection that does not is
//! dropped. Everything after that line is the same on both.

use std::io;
use std::path::{Path, PathBuf};

/// One end of the connection.
#[cfg(unix)]
pub type Stream = std::os::unix::net::UnixStream;
/// One end of the connection.
#[cfg(not(unix))]
pub type Stream = std::net::TcpStream;

/// A directory for socket paths in tests: short, because Unix socket paths are limited to
/// about 100 bytes.
pub fn short_temp_dir() -> PathBuf {
    if cfg!(unix) {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    }
}

/// Two connected ends, for a server running inside the same process.
pub fn pair() -> io::Result<(Stream, Stream)> {
    #[cfg(unix)]
    {
        Stream::pair()
    }
    #[cfg(not(unix))]
    {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let ours = Stream::connect(listener.local_addr()?)?;
        let from = ours.local_addr()?;
        // Someone else on this machine may reach the port first: take only our own connection.
        loop {
            let (theirs, peer) = listener.accept()?;
            if peer == from {
                ours.set_nodelay(true)?;
                theirs.set_nodelay(true)?;
                return Ok((ours, theirs));
            }
        }
    }
}

/// Connects to the backend listening at `path` (the host's side). `NotFound` and
/// `ConnectionRefused` mean it is not listening (yet).
pub fn connect(path: &Path) -> io::Result<Stream> {
    #[cfg(unix)]
    {
        Stream::connect(path)
    }
    #[cfg(not(unix))]
    {
        use std::io::Write;
        let endpoint = tcp::Endpoint::read(path)?;
        let mut stream = Stream::connect((std::net::Ipv4Addr::LOCALHOST, endpoint.port))?;
        stream.set_nodelay(true)?;
        stream.write_all(endpoint.hello().as_bytes())?;
        Ok(stream)
    }
}

/// The backend's side: listening at a path.
pub struct Listener {
    path: PathBuf,
    #[cfg(unix)]
    inner: std::os::unix::net::UnixListener,
    #[cfg(not(unix))]
    inner: std::net::TcpListener,
    #[cfg(not(unix))]
    token: String,
}

impl Listener {
    /// Listens at `path` (replacing what was there), so that only this user may connect.
    pub fn bind(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let inner = std::os::unix::net::UnixListener::bind(path)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
            inner.set_nonblocking(true)?;
            Ok(Self {
                path: path.to_path_buf(),
                inner,
            })
        }
        #[cfg(not(unix))]
        {
            let inner = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
            inner.set_nonblocking(true)?;
            let endpoint = tcp::Endpoint {
                port: inner.local_addr()?.port(),
                token: tcp::new_token(),
            };
            endpoint.write(path)?;
            Ok(Self {
                path: path.to_path_buf(),
                inner,
                token: endpoint.token,
            })
        }
    }

    /// The next connection, or `None` when no one has connected yet. Does not wait.
    pub fn accept(&self) -> io::Result<Option<Stream>> {
        let stream = match self.inner.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e),
        };
        stream.set_nonblocking(false)?;
        #[cfg(not(unix))]
        {
            if !tcp::greeted(&stream, &self.token) {
                return Ok(None);
            }
            stream.set_nodelay(true)?;
        }
        Ok(Some(stream))
    }

    /// Stops listening and removes the path, so no one else can connect.
    pub fn close(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The Windows side of the transport: the file at the socket path and the first line.
#[cfg(not(unix))]
pub mod tcp {
    use std::io::{self, Read};
    use std::path::Path;
    use std::time::Duration;

    /// How long a new connection gets to send its token.
    const GREETING_TIMEOUT: Duration = Duration::from_secs(2);

    /// What the file at the socket path says.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Endpoint {
        /// The loopback port the backend listens on.
        pub port: u16,
        /// What to send first.
        pub token: String,
    }

    impl Endpoint {
        /// Reads the file. `NotFound` when the backend is not listening (yet).
        pub fn read(path: &Path) -> io::Result<Self> {
            let text = std::fs::read_to_string(path)?;
            let bad = || io::Error::new(io::ErrorKind::InvalidData, "not an app endpoint file");
            let (port, token) = text.trim().split_once(' ').ok_or_else(bad)?;
            if token.is_empty() || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad());
            }
            Ok(Self {
                port: port.parse().map_err(|_| bad())?,
                token: token.to_owned(),
            })
        }

        /// The first line to send on a new connection.
        pub fn hello(&self) -> String {
            format!("{}\n", self.token)
        }

        /// Writes the file in one step: a reader sees all of it or none.
        pub(super) fn write(&self, path: &Path) -> io::Result<()> {
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, format!("{} {}\n", self.port, self.token))?;
            std::fs::rename(&tmp, path)
        }
    }

    /// 128 random bits in hex. The standard library seeds each `RandomState` from the system's
    /// random numbers; that is the only source without another dependency.
    pub(super) fn new_token() -> String {
        use std::hash::{BuildHasher, Hasher};
        (0..2)
            .map(|i| {
                let mut h = std::collections::hash_map::RandomState::new().build_hasher();
                h.write_u64(i);
                format!("{:016x}", h.finish())
            })
            .collect()
    }

    /// Whether the connection starts with the token line. Reads exactly that line.
    pub(super) fn greeted(mut stream: &std::net::TcpStream, token: &str) -> bool {
        if stream.set_read_timeout(Some(GREETING_TIMEOUT)).is_err() {
            return false;
        }
        let mut line = Vec::with_capacity(token.len() + 1);
        let mut byte = [0u8; 1];
        while line.len() <= token.len() {
            match stream.read(&mut byte) {
                Ok(1) if byte[0] == b'\n' => {
                    return line == token.as_bytes() && stream.set_read_timeout(None).is_ok();
                }
                Ok(1) => line.push(byte[0]),
                _ => return false,
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn a_pair_carries_lines_both_ways() -> io::Result<()> {
        let (mut a, mut b) = pair()?;
        a.write_all(b"ping\n")?;
        let mut line = String::new();
        BufReader::new(b.try_clone()?).read_line(&mut line)?;
        assert_eq!(line, "ping\n");
        b.write_all(b"pong\n")?;
        line.clear();
        BufReader::new(a).read_line(&mut line)?;
        assert_eq!(line, "pong\n");
        Ok(())
    }

    #[test]
    fn nothing_listens_at_a_missing_path() -> io::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("la")
            .tempdir_in(short_temp_dir())?;
        let kind = connect(&dir.path().join("none.sock"))
            .err()
            .map(|e| e.kind());
        assert_eq!(kind, Some(io::ErrorKind::NotFound));
        Ok(())
    }

    #[cfg(not(unix))]
    #[test]
    fn a_connection_without_the_token_is_dropped() -> io::Result<()> {
        let dir = tempfile::Builder::new().prefix("la").tempdir()?;
        let path = dir.path().join("s.sock");
        let listener = Listener::bind(&path)?;
        let port = tcp::Endpoint::read(&path)?.port;
        let mut stranger = Stream::connect((std::net::Ipv4Addr::LOCALHOST, port))?;
        stranger.write_all(b"00000000000000000000000000000000\n")?;
        // The listener takes the connection, reads the line and drops it: the stranger sees
        // its end closed.
        stranger.set_read_timeout(Some(std::time::Duration::from_millis(10)))?;
        let mut dropped = false;
        for _ in 0..400 {
            assert!(listener.accept()?.is_none(), "a wrong token was let in");
            match std::io::Read::read(&mut stranger, &mut [0u8; 1]) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                _ => {
                    dropped = true;
                    break;
                }
            }
        }
        assert!(dropped, "the stranger was kept waiting");
        let ours = connect(&path)?;
        let mut got = None;
        for _ in 0..400 {
            got = listener.accept()?;
            if got.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(got.is_some(), "the right token was not let in");
        drop(ours);
        listener.close();
        assert!(!path.exists());
        Ok(())
    }
}
