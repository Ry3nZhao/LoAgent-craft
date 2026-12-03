//! The agent's requests for an interface whose app cannot read or write files by path in the
//! browser (its engine's file commands fail there): the interface reads the files a call names
//! through loagentd before it runs, and writes what it produces through loagentd before
//! answering.
//!
//! [`Calls::pump`] runs the requests that arrived, in order, between frames: for each tool call
//! it asks the interface which files it reads; those are fetched first (the requests behind it
//! wait, so the editor sees them in order), then the request goes to the app's MCP server. While
//! the server handles it, the interface's backend takes the files with [`Calls::file`] and
//! queues what it writes with [`Calls::write`]; the answer goes back once every file is written,
//! or as a tool error saying which one could not be.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use crate::mcp::{self, ToolCall};
use crate::{Link, Options};

/// A file to write, and what to do once it is written (mark the document saved, say so).
pub struct Write {
    pub path: String,
    pub bytes: Vec<u8>,
    pub then: Option<Box<dyn FnOnce()>>,
}

impl Write {
    pub fn new(path: String, bytes: Vec<u8>) -> Self {
        Self {
            path,
            bytes,
            then: None,
        }
    }

    /// Runs `then` once the file is written.
    pub fn then(mut self, then: impl FnOnce() + 'static) -> Self {
        self.then = Some(Box::new(then));
        self
    }
}

/// Writes `writes` in order through loagentd, stopping at the first failure; each one's `then`
/// runs once it is written. `Ok` lists the files written; the error names the file that failed
/// (and those written before it).
pub async fn write_files(opts: &Options, writes: Vec<Write>) -> Result<Vec<String>, String> {
    let mut done: Vec<String> = Vec::new();
    for w in writes {
        if let Err(e) = crate::write_file(opts, &w.path, &w.bytes).await {
            let mut msg = format!("{}: {e}", w.path);
            if !done.is_empty() {
                msg.push_str(&format!(" ({} written before it)", done.join(", ")));
            }
            return Err(msg);
        }
        if let Some(then) = w.then {
            then();
        }
        done.push(w.path);
    }
    Ok(done)
}

struct State {
    link: Link,
    opts: Options,
    /// Requests in order; `true` once the files the request names are read.
    queue: RefCell<VecDeque<(String, bool)>>,
    /// The head of the queue is waiting for its files.
    reading: Cell<bool>,
    /// The files the request being handled named (path → bytes).
    files: RefCell<HashMap<String, Vec<u8>>>,
    /// What the request being handled writes.
    writes: RefCell<Vec<Write>>,
    /// Asks for a frame (files arrived).
    wake: Box<dyn Fn()>,
}

/// The agent's requests for one interface (see the module docs). Clones share it.
#[derive(Clone)]
pub struct Calls(Rc<State>);

impl Calls {
    /// Requests come from `link`; `wake` asks the app for a frame, where [`Calls::pump`] runs.
    pub fn new(link: Link, opts: Options, wake: impl Fn() + 'static) -> Self {
        Self(Rc::new(State {
            link,
            opts,
            queue: RefCell::new(VecDeque::new()),
            reading: Cell::new(false),
            files: RefCell::new(HashMap::new()),
            writes: RefCell::new(Vec::new()),
            wake: Box::new(wake),
        }))
    }

    /// The bytes of a file the request being handled named, read before it ran.
    pub fn file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.0
            .files
            .borrow_mut()
            .remove(path)
            .ok_or_else(|| format!("{path}: the file was not read"))
    }

    /// Writes a file for the request being handled: its answer waits until it is written.
    pub fn write(&self, write: Write) {
        self.0.writes.borrow_mut().push(write);
    }

    /// Runs the requests that arrived, in order. `reads` names the files a tool call reads
    /// (absolute paths); `handle` answers one request (the app's MCP server).
    pub fn pump(
        &self,
        reads: impl Fn(&ToolCall) -> Vec<String>,
        mut handle: impl FnMut(&str) -> Option<String>,
    ) {
        let incoming = self.0.link.take();
        self.0
            .queue
            .borrow_mut()
            .extend(incoming.into_iter().map(|l| (l, false)));
        while !self.0.reading.get() {
            let Some((line, read)) = self.0.queue.borrow_mut().pop_front() else {
                break;
            };
            if !read && let Some(call) = mcp::tool_call(&line) {
                let paths = reads(&call);
                if !paths.is_empty() {
                    self.read_first(line, call, paths);
                    break;
                }
            }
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
                log::error!("writing for a notification: {e}");
            }
            (state.wake)();
        });
    }

    /// Reads the files a request names, then puts it back at the head of the queue.
    fn read_first(&self, line: String, call: ToolCall, paths: Vec<String>) {
        self.0.reading.set(true);
        let state = self.0.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let mut read = HashMap::new();
            let mut failed = None;
            for p in paths {
                match crate::read_file(&state.opts, &p).await {
                    Ok(bytes) => {
                        read.insert(p, bytes);
                    }
                    Err(e) => {
                        failed = Some(format!("{p}: {e}"));
                        break;
                    }
                }
            }
            match failed {
                Some(e) => state.link.send(&mcp::tool_reply(&call.id, &e, true)),
                None => {
                    state.files.borrow_mut().extend(read);
                    state.queue.borrow_mut().push_front((line, true));
                }
            }
            state.reading.set(false);
            (state.wake)();
        });
    }
}
