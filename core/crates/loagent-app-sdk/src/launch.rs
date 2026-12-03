//! The backend's side of the launch contract.

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::transport::{Listener, Stream};
use crate::{HOST_API, env};

/// How long [`Launch::accept`] waits for the host by default.
pub const ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);

/// What the host told the backend when it started it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The app's id.
    pub app_id: String,
    /// The host interface version.
    pub host_api: u32,
    /// Where to listen.
    pub socket: PathBuf,
    /// The workspace root: the only directory to read and write.
    pub root: PathBuf,
    /// The app's own data directory.
    pub data_dir: PathBuf,
    /// A resident backend (`LOAGENT_APP_RESIDENT=1`): it keeps running when the host goes
    /// and accepts the host again when it comes back.
    pub resident: bool,
}

impl Launch {
    /// Reads the launch contract from the environment. Fails when a variable is missing or
    /// the host speaks a newer interface than this SDK.
    pub fn from_env() -> Result<Self, String> {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("{name} is not set; this program is started by LoAgent"))
        };
        let host_api = var(env::HOST_API)?
            .to_string_lossy()
            .parse::<u32>()
            .map_err(|e| format!("{}: {e}", env::HOST_API))?;
        if host_api == 0 || host_api > HOST_API {
            return Err(format!(
                "the host speaks interface {host_api}; this backend speaks {HOST_API}"
            ));
        }
        Ok(Self {
            app_id: var(env::APP_ID)?.to_string_lossy().into_owned(),
            host_api,
            socket: PathBuf::from(var(env::SOCKET)?),
            root: PathBuf::from(var(env::ROOT)?),
            data_dir: PathBuf::from(var(env::DATA)?),
            resident: std::env::var(env::RESIDENT).is_ok_and(|v| v == "1"),
        })
    }

    /// Binds the socket (only this user may connect), waits up to `timeout` for the host, and
    /// returns the connection. The socket file is removed once the host is connected, so no
    /// one else can connect.
    pub fn accept(&self, timeout: Duration) -> io::Result<Stream> {
        let listener = Listener::bind(&self.socket)?;
        let deadline = Instant::now() + timeout;
        let stream = loop {
            match listener.accept() {
                Ok(Some(stream)) => break stream,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        listener.close();
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "the host did not connect",
                        ));
                    }
                    // Quick at first (the host connects right after starting the backend),
                    // then gently for a resident backend waiting for loagentd to come back.
                    let pause = if deadline.saturating_duration_since(Instant::now())
                        > timeout.saturating_sub(Duration::from_secs(2))
                    {
                        10
                    } else {
                        100
                    };
                    std::thread::sleep(Duration::from_millis(pause));
                }
                Err(e) => {
                    listener.close();
                    return Err(e);
                }
            }
        };
        listener.close();
        Ok(stream)
    }
}

/// The usual start of a backend: reads the launch contract, waits for the host, and returns
/// the contract with the connection split into a line reader and a writer.
pub fn connect() -> Result<(Launch, BufReader<Stream>, Stream), String> {
    let launch = Launch::from_env()?;
    let stream = launch
        .accept(ACCEPT_TIMEOUT)
        .map_err(|e| format!("waiting for LoAgent on {}: {e}", launch.socket.display()))?;
    let reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    Ok((launch, reader, stream))
}

/// Serves newline-delimited messages on `stream` until the host closes it: each line goes to
/// `handle`, and its answer (if any) is written back as one line.
pub fn serve_lines(
    stream: Stream,
    mut handle: impl FnMut(&str) -> Option<String>,
) -> io::Result<()> {
    let mut out = stream.try_clone()?;
    for line in BufReader::new(stream).lines() {
        let line = line?;
        if let Some(reply) = handle(&line) {
            out.write_all(reply.as_bytes())?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_one_connection_and_echoes() -> io::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("la")
            .tempdir_in(crate::transport::short_temp_dir())?;
        let launch = Launch {
            app_id: "t".into(),
            host_api: 1,
            socket: dir.path().join("s.sock"),
            root: dir.path().into(),
            data_dir: dir.path().into(),
            resident: false,
        };
        let socket = launch.socket.clone();
        let server = std::thread::spawn(move || -> io::Result<()> {
            let stream = launch.accept(Duration::from_secs(5))?;
            serve_lines(stream, |l| (!l.is_empty()).then(|| format!("echo {l}")))
        });
        let mut client = loop {
            match crate::transport::connect(&socket) {
                Ok(s) => break s,
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        client.write_all(b"hi\n\nthere\n")?;
        client.shutdown(std::net::Shutdown::Write)?;
        let lines: Vec<String> = BufReader::new(client).lines().collect::<io::Result<_>>()?;
        assert_eq!(lines, ["echo hi", "echo there"]);
        server
            .join()
            .map_err(|_| io::Error::other("server thread"))??;
        assert!(!socket.exists(), "socket file removed once connected");
        Ok(())
    }

    #[test]
    fn times_out_without_a_host() -> io::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("la")
            .tempdir_in(crate::transport::short_temp_dir())?;
        let launch = Launch {
            app_id: "t".into(),
            host_api: 1,
            socket: dir.path().join("s.sock"),
            root: dir.path().into(),
            data_dir: dir.path().into(),
            resident: false,
        };
        let err = launch
            .accept(Duration::from_millis(50))
            .err()
            .map(|e| e.kind());
        assert_eq!(err, Some(io::ErrorKind::TimedOut));
        Ok(())
    }
}
