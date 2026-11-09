//! Mount-free provider transport. pere owns the terminal; this loop owns the socket.
use crate::provider::CardFilesystem;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(not(feature = "socket-viewer"))]
pub const RECORD_BYTES: usize = 2 * 1024 * 1024;
// Four MiB documents can expand sixfold through JSON escaping. This is a
// negotiated ceiling; ordinary small records retain their existing storage.
#[cfg(feature = "socket-viewer")]
pub const RECORD_BYTES: usize = 32 * 1024 * 1024;
const PENDING_REQUESTS: usize = 32;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

pub struct ProviderConnection {
    stream: UnixStream,
    pub backend: CardFilesystem,
    incoming: Vec<u8>,
    pub outgoing: Vec<u8>,
    responses: HashMap<String, Value>,
    next_id: u64,
}

impl ProviderConnection {
    pub fn new(stream: UnixStream, backend: CardFilesystem) -> Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            backend,
            incoming: Vec::with_capacity(65536),
            outgoing: Vec::with_capacity(65536),
            responses: HashMap::new(),
            next_id: 0,
        })
    }

    pub fn send(&mut self, mut message: Value) -> Result<()> {
        message["jsonrpc"] = json!("2.0");
        let mut record = serde_json::to_vec(&message)?;
        record.push(b'\n');
        if record.len() > RECORD_BYTES || self.outgoing.len() + record.len() > 4 * RECORD_BYTES {
            bail!("provider output exceeds byte limit");
        }
        self.outgoing.extend(record);
        Ok(())
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<String> {
        self.next_id += 1;
        let id = format!("controller:{}", self.next_id);
        self.send(json!({"id": id, "method": method, "params": params}))?;
        Ok(id)
    }

    pub fn handle(&mut self, message: Value) -> Result<()> {
        if !message.is_object() || message["jsonrpc"] != "2.0" {
            bail!("expected JSON-RPC 2.0 record");
        }
        let id = message["id"].as_str().unwrap_or("");
        let Some(method) = message["method"].as_str() else {
            if id.starts_with("controller:") {
                if self.responses.len() >= PENDING_REQUESTS {
                    bail!("too many controller responses");
                }
                self.responses.insert(id.to_owned(), message);
            }
            return Ok(());
        };
        if method == "request.cancel" {
            return Ok(());
        }
        if !id.starts_with("pere:") {
            bail!("provider request requires pere: identity");
        }
        let id = id.to_owned();
        let result = self.provider_request(method, &message["params"]);
        match result {
            Ok(Some(result)) => self.send(json!({"id":id,"result":result})),
            Ok(None) => self.send(json!({"id":id,"error":{"code":-32601,"message":"unsupported read-only operation"}})),
            Err(error) => self.send(json!({"id":id,"error":{"code":-32001,"message":error.to_string()}})),
        }
    }

    fn provider_request(&mut self, method: &str, params: &Value) -> Result<Option<Value>> {
        if params["provider"] != "cards" {
            bail!("unknown provider");
        }
        if !matches!(method, "fs.read" | "fs.resolve" | "fs.list") {
            return Ok(None);
        }
        let uri = params["uri"].as_str().context("missing resource URI")?;
        let result = match method {
            "fs.read" => self.backend.read(uri, params["revision"].as_str(), true)?,
            "fs.resolve" => self.backend.resolve(
                uri,
                params["target"].as_str().context("missing link target")?,
            )?,
            "fs.list" => {
                let recursive = params["recursive"].as_bool().unwrap_or(false);
                let entries = self
                    .backend
                    .entries(uri, recursive)?
                    .into_iter()
                    .map(|uri| json!({"uri": uri}))
                    .collect::<Vec<_>>();
                json!({"entries": entries})
            }
            _ => return Ok(None),
        };
        Ok(Some(result))
    }

    pub fn pump(&mut self, timeout: Duration) -> Result<()> {
        self.pump_with_watch(timeout, None).map(|_| ())
    }

    fn pump_with_watch(&mut self, timeout: Duration, watch: Option<i32>) -> Result<bool> {
        let mut descriptors = [
            libc::pollfd {
                fd: self.stream.as_raw_fd(),
                events: libc::POLLIN
                    | if self.outgoing.is_empty() {
                        0
                    } else {
                        libc::POLLOUT
                    },
                revents: 0,
            },
            libc::pollfd {
                fd: watch.unwrap_or(-1),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: descriptors contains two live pollfd values for the entire call.
        let status = unsafe {
            libc::poll(
                descriptors.as_mut_ptr(),
                descriptors.len() as libc::nfds_t,
                timeout.as_millis().min(i32::MAX as u128) as i32,
            )
        };
        if status < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                return Ok(false);
            }
            return Err(error.into());
        }
        if descriptors[0].revents & libc::POLLOUT != 0 {
            match self.stream.write(&self.outgoing) {
                Ok(written) => {
                    self.outgoing.drain(..written);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        if descriptors[0].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
            let mut bytes = [0; 65536];
            match self.stream.read(&mut bytes) {
                Ok(0) => bail!("viewer disconnected"),
                Ok(count) => self.incoming.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            self.decode_records()?;
        }
        Ok(descriptors[1].revents != 0)
    }

    fn decode_records(&mut self) -> Result<()> {
        let mut consumed = 0;
        while let Some(end) = self.incoming[consumed..]
            .iter()
            .position(|byte| *byte == b'\n')
        {
            if end > RECORD_BYTES {
                bail!("provider record exceeds byte limit");
            }
            let message = serde_json::from_slice(&self.incoming[consumed..consumed + end])?;
            consumed += end + 1;
            self.handle(message)?;
        }
        self.incoming.drain(..consumed);
        if self.incoming.len() > RECORD_BYTES {
            bail!("unterminated provider record exceeds byte limit");
        }
        Ok(())
    }

    pub fn await_reply(&mut self, id: &str, deadline: Instant) -> Result<Value> {
        loop {
            if let Some(message) = self.responses.remove(id) {
                if let Some(error) = message.get("error") {
                    bail!(
                        "{}",
                        error["message"]
                            .as_str()
                            .unwrap_or("viewer rejected controller request")
                    );
                }
                return Ok(message["result"].clone());
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("viewer controller request timed out")?;
            self.pump(remaining.min(Duration::from_millis(100)))?;
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.request(method, params)?;
        self.await_reply(&id, Instant::now() + REQUEST_TIMEOUT)
    }
}

pub fn initialize_params() -> Value {
    json!({
        "version": 1,
        "providers": [{
            "id": "cards",
            "schemes": ["cards"],
            "scopes": ["cards:"],
            "capabilities": ["read", "resolve", "list"],
        }],
        "limits": {
            "record_bytes": RECORD_BYTES,
            "pending_requests": PENDING_REQUESTS,
        },
    })
}

fn resource_ready(snapshot: &Value, expected: &[String]) -> bool {
    if snapshot["busy"] != false {
        return false;
    }
    let Some(selected) = snapshot["frames"][0]["windows"][0]["buffer"].as_str() else {
        return false;
    };
    snapshot["buffers"].as_array().is_some_and(|buffers| {
        buffers.iter().any(|buffer| {
            buffer["id"] == selected
                && buffer["uri"]
                    .as_str()
                    .is_some_and(|uri| expected.iter().any(|candidate| candidate == uri))
        })
    })
}

pub fn await_initial_resource(
    connection: &mut ProviderConnection,
    mut snapshot: Value,
    expected: &[String],
    deadline: Instant,
) -> Result<Value> {
    while !resource_ready(&snapshot, expected) {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .context("viewer initial resource did not become ready")?;
        connection.pump(remaining.min(Duration::from_millis(100)))?;
        let id = connection.request("session.snapshot", json!({}))?;
        snapshot = connection.await_reply(&id, deadline)?;
    }
    Ok(snapshot)
}

/// The peer went away: an orderly end of stream, or a write/read refused
/// because the viewer closed the socket (possibly with requests unread).
fn viewer_disconnected(error: &anyhow::Error) -> bool {
    if let Some(error) = error.downcast_ref::<std::io::Error>() {
        return matches!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::UnexpectedEof
        );
    }
    error.to_string() == "viewer disconnected"
}

#[derive(Clone, Copy)]
pub enum ViewerStyle {
    Interactive,
    Pretty,
    Plain,
}

pub struct ViewerResult {
    pub code: i32,
    pub stdout: Vec<u8>,
}

pub fn launch_viewer(backend: CardFilesystem, uris: Vec<String>, binary: &str) -> Result<i32> {
    Ok(launch_resources(backend, uris, Path::new(binary), ViewerStyle::Interactive)?.code)
}

/// Service one viewer lifetime. Documents travel over the socket, never stdin.
pub fn launch(
    backend: CardFilesystem,
    uris: Vec<String>,
    binary: &Path,
    style: ViewerStyle,
) -> Result<ViewerResult> {
    launch_resources(backend, uris, binary, style)
}

fn launch_resources(
    mut backend: CardFilesystem,
    mut uris: Vec<String>,
    binary: &Path,
    style: ViewerStyle,
) -> Result<ViewerResult> {
    if uris.is_empty() {
        uris.push("cards:active/".into());
    }
    for uri in &uris {
        backend.canonical(uri)?;
    }
    if !matches!(style, ViewerStyle::Interactive) && uris.len() != 1 {
        bail!("socket printing requires exactly one resource");
    }
    let (controller, viewer) = UnixStream::pair()?;
    let descriptor = viewer.as_raw_fd();
    // SAFETY: the descriptor is owned by viewer and remains live through spawn.
    let flags = unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: clear close-on-exec on the one descriptor explicitly passed to pere.
    if unsafe { libc::fcntl(descriptor, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let interactive = matches!(style, ViewerStyle::Interactive);
    let mut watch = crate::provider_watch::ResourceWatch::new(&backend)?;
    let mut initialization = initialize_params();
    if interactive && let Some(resource) = backend.initial_resource(&uris[0])? {
        initialization["initial_resource"] = resource;
    }
    let mut capture = (!interactive).then(tempfile::tempfile).transpose()?;
    let mut command = Command::new(binary);
    command.args(["--frontend-fd", &descriptor.to_string(), &uris[0]]);
    command.arg(match style {
        ViewerStyle::Interactive => "--tui",
        ViewerStyle::Pretty => "--pretty",
        ViewerStyle::Plain => "--plain",
    });
    command.stdin(if interactive {
        Stdio::inherit()
    } else {
        Stdio::null()
    });
    command.stderr(Stdio::inherit());
    if let Some(file) = &capture {
        command.stdout(file.try_clone()?);
        if matches!(style, ViewerStyle::Pretty)
            && std::io::IsTerminal::is_terminal(&std::io::stdout())
        {
            command.env("CLICOLOR_FORCE", "1");
        }
    }
    let mut child = command.spawn()?;
    drop(viewer);
    let mut connection = ProviderConnection::new(controller, backend)?;
    let result = (|| {
        let mut snapshot = connection.call("session.initialize", initialization)?;
        if !interactive && snapshot["mode"] != "print" {
            bail!(
                "pere lacks socket printing support; upgrade peregrine from https://github.com/tavisrudd/peregrine"
            );
        }
        if interactive && uris.len() > 1 {
            // The viewer installs what fs.resolve answers: a card source
            // resolves to its physical file: URI, so the snapshot names it.
            let mut expected = vec![uris[0].clone(), connection.backend.canonical(&uris[0])?];
            if let Some(resolved) = connection
                .backend
                .resolve(&uris[0], &uris[0])
                .ok()
                .and_then(|resolved| resolved["uri"].as_str().map(str::to_owned))
            {
                expected.push(resolved);
            }
            snapshot = await_initial_resource(
                &mut connection,
                snapshot,
                &expected,
                Instant::now() + REQUEST_TIMEOUT,
            )?;
        }
        for uri in &uris[1..] {
            let window = &snapshot["frames"][0]["windows"][0];
            connection.call(
                "ui.open",
                json!({
                    "session": snapshot["session"],
                    "connection": snapshot["connection"],
                    "frame": snapshot["frames"][0]["id"],
                    "window": window["id"],
                    "buffer": window["buffer"],
                    "uri": uri,
                }),
            )?;
            snapshot = connection.call("session.snapshot", json!({}))?;
        }
        let refresh_interval = Duration::from_secs(60);
        let mut next_refresh = Instant::now() + refresh_interval;
        let mut watched_count = connection.backend.watched.len();
        let refreshed_watch = crate::provider_watch::ResourceWatch::new(&connection.backend)?;
        let pending_change = watch.drain()?;
        watch = refreshed_watch;
        if pending_change {
            for change in connection.backend.changes()? {
                connection.send(json!({"method":"fs.changed","params":change}))?;
            }
        }
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status.code().unwrap_or(1));
            }
            let mut pending_change = false;
            if watched_count != connection.backend.watched.len() {
                let refreshed_watch =
                    crate::provider_watch::ResourceWatch::new(&connection.backend)?;
                pending_change = watch.drain()?;
                watch = refreshed_watch;
                watched_count = connection.backend.watched.len();
            }
            let changed = pending_change
                || connection.pump_with_watch(
                    next_refresh.saturating_duration_since(Instant::now()),
                    watch.descriptor(),
                )?;
            let timed = Instant::now() >= next_refresh;
            if changed {
                watch.drain()?;
                // Install fresh watches before reading the new snapshot, including
                // newly created directories and replaced dependency paths.
                watch = crate::provider_watch::ResourceWatch::new(&connection.backend)?;
            }
            if changed
                || (timed
                    && (watch.descriptor().is_none()
                        || connection.backend.time_dependent_watches()))
            {
                for change in connection.backend.changes()? {
                    connection.send(json!({"method":"fs.changed","params":change}))?;
                }
            }
            if timed {
                next_refresh = Instant::now() + refresh_interval;
            }
        }
    })();
    let code = match result {
        Ok(code) => code,
        // A viewer that exits (or closes its end) before or during the
        // exchange reports through its exit status, as with the stdin
        // handoff; the transport error is only a symptom of that exit.
        Err(error) if viewer_disconnected(&error) => child.wait()?.code().unwrap_or(1),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let mut stdout = Vec::new();
    if let Some(file) = &mut capture {
        use std::io::{Seek, SeekFrom};
        if file.metadata()?.len() > 16 * crate::provider::MAX_BYTES as u64 {
            bail!("viewer output exceeds capture limit");
        }
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut stdout)?;
    }
    Ok(ViewerResult { code, stdout })
}
