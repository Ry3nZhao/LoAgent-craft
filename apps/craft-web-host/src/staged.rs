//! The agent's requests for an interface whose calls need more than a fixed list of files read
//! first: a session or project that names its media inside it, a folder to look at before
//! choosing a free name. Like [`crate::calls`], but what a call needs is prepared by a future
//! the interface gives ([`Prepare`]), which may read one file, look inside it and read more.
//!
//! [`Staged::pump`] runs the requests that arrived, in order, between frames: for each tool call
//! the interface may return a future preparing it; the requests behind it wait until it is done
//! (so the editor sees them in order), then the request goes to the app's MCP server with the
//! prepared files at hand ([`Staged::file`]). What the call writes ([`Staged::write`]) is written
//! through loagentd before the answer goes back, as with `calls`. A reply the interface can only
//! give later (a screenshot waiting for its frame) is sent with [`Staged::send`].

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use crate::calls::{Write, write_files};
use crate::mcp::{self, ToolCall};
use crate::{Link, Options};

/// What a call needs, by key (usually an absolute path; an interface may use other keys, such
/// as a folder's listing).
pub type Files = HashMap<String, Vec<u8>>;

/// A future preparing a call: the files it needs, or why they could not be had (the call then
/// fails with that as its tool error, without running).
pub type Prepare = Pin<Box<dyn Future<Output = Result<Files, String>>>>;

/// Reads `paths` through loagentd, in order; the error names the file that could not be read.
pub fn read_all(opts: Options, paths: Vec<String>) -> Prepare {
    Box::pin(async move {
        let mut files = Files::new();
        for p in paths {
            let bytes = crate::read_file(&opts, &p)
                .await
                .map_err(|e| format!("{p}: {e}"))?;
            files.insert(p, bytes);
        }
        Ok(files)
    })
}

/// The names in a workspace folder (files and folders, without hidden ones), through loagentd;
/// an empty list when the folder does not exist.
pub async fn list_dir(opts: &Options, dir: &str) -> Result<Vec<(String, bool)>, String> {
    let url = format!("{}/api/files/list?path={}", opts.api, crate::encode(dir));
    let bytes = match crate::fetch_bytes(&url, Some(&opts.token)).await {
        Ok(b) => b,
        // 400: not a folder (missing); 403 (outside the workspace) is an error.
        Err(e) if e.starts_with("400") => return Ok(Vec::new()),
        Err(e) => return Err(format!("{dir}: {e}")),
    };
    let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(v.get("entries")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    let name = e.get("name")?.as_str()?.to_owned();
                    let dir = e.get("dir").and_then(serde_json::Value::as_bool) == Some(true);
                    Some((name, dir))
                })
                .collect()
        })
        .unwrap_or_default())
}

struct State {
    link: Link,
    opts: Options,
    /// Requests in order, with what was prepared for them once it is.
    queue: RefCell<VecDeque<(String, Option<Files>)>>,
    /// The head of the queue is being prepared.
    preparing: Cell<bool>,
    /// What the request being handled was prepared with.
    files: RefCell<Files>,
    /// What the request being handled writes.
    writes: RefCell<Vec<Write>>,
    wake: Box<dyn Fn()>,
}

/// The agent's requests for one interface (see the module docs). Clones share it.
#[derive(Clone)]
pub struct Staged(Rc<State>);

impl Staged {
    /// Requests come from `link`; `wake` asks the app for a frame, where [`Staged::pump`] runs.
    pub fn new(link: Link, opts: Options, wake: impl Fn() + 'static) -> Self {
        Self(Rc::new(State {
            link,
            opts,
            queue: RefCell::new(VecDeque::new()),
            preparing: Cell::new(false),
            files: RefCell::new(Files::new()),
            writes: RefCell::new(Vec::new()),
            wake: Box::new(wake),
        }))
    }

    /// Takes something the request being handled was prepared with.
    pub fn file(&self, key: &str) -> Result<Vec<u8>, String> {
        self.0
            .files
            .borrow_mut()
            .remove(key)
            .ok_or_else(|| format!("{key}: the file was not read"))
    }

    /// Takes everything the request being handled was prepared with.
    pub fn take_files(&self) -> Files {
        std::mem::take(&mut *self.0.files.borrow_mut())
    }

    /// Whether the request being handled was prepared with `key`.
    pub fn has(&self, key: &str) -> bool {
        self.0.files.borrow().contains_key(key)
    }

    /// Writes a file for the request being handled: its answer waits until it is written.
    pub fn write(&self, write: Write) {
        self.0.writes.borrow_mut().push(write);
    }

    /// Sends a reply given later (outside [`Staged::pump`]'s `handle`).
    pub fn send(&self, reply: &str) {
        self.0.link.send(reply);
    }

    /// Runs the requests that arrived, in order. `prepare` gives the future preparing a tool
    /// call, if it needs one; `handle` answers one request (the app's MCP server), or returns
    /// `None` when its answer goes later through [`Staged::send`].
    pub fn pump(
        &self,
        prepare: impl Fn(&ToolCall) -> Option<Prepare>,
        mut handle: impl FnMut(&str) -> Option<String>,
    ) {
        let incoming = self.0.link.take();
        self.0
            .queue
            .borrow_mut()
            .extend(incoming.into_iter().map(|l| (l, None)));
        while !self.0.preparing.get() {
            let Some((line, prepared)) = self.0.queue.borrow_mut().pop_front() else {
                break;
            };
            let files = match prepared {
                Some(files) => files,
                None => match mcp::tool_call(&line).and_then(|c| prepare(&c).map(|p| (c, p))) {
                    Some((call, future)) => {
                        self.prepare_first(line, call, future);
                        break;
                    }
                    None => Files::new(),
                },
            };
            *self.0.files.borrow_mut() = files;
            let reply = handle(&line);
            self.0.files.borrow_mut().clear();
            let writes = std::mem::take(&mut *self.0.writes.borrow_mut());
            self.answer(reply, writes);
        }
    }

    /// Sends `reply` once `writes` are written; a failed write turns it into a tool error.
    fn answer(&self, reply: Option<String>, writes: Vec<Write>) {
        if writes.is_empty() {
            if let Some(reply) = reply {
                self.0.link.send(&reply);
            }
            return;
        }
        let state = self.0.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let outcome = write_files(&state.opts, writes).await;
            if let Some(reply) = reply {
                match outcome {
                    Ok(_) => state.link.send(&reply),
                    Err(e) => state.link.send(&mcp::into_tool_error(&reply, &e)),
                }
            } else if let Err(e) = outcome {
                log::error!("writing for a request: {e}");
            }
            (state.wake)();
        });
    }

    /// Runs `future`, then puts the request back at the head of the queue with what it prepared.
    fn prepare_first(&self, line: String, call: ToolCall, future: Prepare) {
        self.0.preparing.set(true);
        let state = self.0.clone();
        wasm_bindgen_futures::spawn_local(async move {
            match future.await {
                Ok(files) => state.queue.borrow_mut().push_front((line, Some(files))),
                Err(e) => state.link.send(&mcp::tool_reply(&call.id, &e, true)),
            }
            state.preparing.set(false);
            (state.wake)();
        });
    }
}
