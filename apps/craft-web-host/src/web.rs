//! The browser side: fetches through loagentd and the WebSocket link.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use wasm_bindgen::JsCast as _;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;
use web_sys::{MessageEvent, Request, RequestInit, Response, WebSocket};

use crate::Options;

fn js(e: JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

/// GETs `url` (with loagentd's token when given) and returns the body.
pub async fn fetch_bytes(url: &str, token: Option<&str>) -> Result<Vec<u8>, String> {
    let init = RequestInit::new();
    init.set_method("GET");
    let request = Request::new_with_str_and_init(url, &init).map_err(js)?;
    if let Some(t) = token {
        request
            .headers()
            .set("Authorization", &format!("Bearer {t}"))
            .map_err(js)?;
    }
    let response = send(request).await?;
    let buffer = JsFuture::from(response.array_buffer().map_err(js)?)
        .await
        .map_err(js)?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

async fn send(request: Request) -> Result<Response, String> {
    let window = web_sys::window().ok_or("no window")?;
    let response: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js)?
        .dyn_into()
        .map_err(js)?;
    if response.ok() {
        Ok(response)
    } else {
        let text = match response.text() {
            Ok(p) => JsFuture::from(p)
                .await
                .ok()
                .and_then(|t| t.as_string())
                .unwrap_or_default(),
            Err(_) => String::new(),
        };
        Err(format!(
            "{} {}: {text}",
            response.status(),
            response.status_text()
        ))
    }
}

/// A file's bytes from the workspace.
pub async fn read_file(opts: &Options, path: &str) -> Result<Vec<u8>, String> {
    fetch_bytes(&opts.file_url(path), Some(&opts.token)).await
}

/// Writes a file in the workspace (loagentd replaces it whole, or not at all).
pub async fn write_file(opts: &Options, path: &str, bytes: &[u8]) -> Result<(), String> {
    put_file(&opts.file_url(path), opts, bytes).await
}

/// Writes a file in the workspace, making the directories on the way that do not exist yet
/// (SoundCraft's `Audio Files/`, an export into a new folder).
pub async fn write_file_making_dirs(
    opts: &Options,
    path: &str,
    bytes: &[u8],
) -> Result<(), String> {
    put_file(&format!("{}&mkdir=true", opts.file_url(path)), opts, bytes).await
}

async fn put_file(url: &str, opts: &Options, bytes: &[u8]) -> Result<(), String> {
    let init = RequestInit::new();
    init.set_method("PUT");
    let body = js_sys::Uint8Array::from(bytes);
    init.set_body(&body);
    let request = Request::new_with_str_and_init(url, &init).map_err(js)?;
    request
        .headers()
        .set("Authorization", &format!("Bearer {}", opts.token))
        .map_err(js)?;
    request
        .headers()
        .set("Content-Type", "application/octet-stream")
        .map_err(js)?;
    send(request).await.map(|_| ())
}

/// `len` bytes of a workspace file from byte `start` (fewer at its end): for files too large
/// to read whole into wasm memory, such as long videos.
pub async fn read_range(
    opts: &Options,
    path: &str,
    start: u64,
    len: u64,
) -> Result<Vec<u8>, String> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let init = RequestInit::new();
    init.set_method("GET");
    let request = Request::new_with_str_and_init(&opts.file_url(path), &init).map_err(js)?;
    request
        .headers()
        .set("Authorization", &format!("Bearer {}", opts.token))
        .map_err(js)?;
    request
        .headers()
        .set("Range", &crate::range_header(start, len))
        .map_err(js)?;
    let response = send(request).await?;
    let buf = JsFuture::from(response.array_buffer().map_err(js)?)
        .await
        .map_err(js)?;
    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
    // A server that ignored the range sent the whole file.
    if response.status() == 200 {
        let from = usize::try_from(start)
            .unwrap_or(usize::MAX)
            .min(bytes.len());
        let to = from
            .saturating_add(usize::try_from(len).unwrap_or(usize::MAX))
            .min(bytes.len());
        return Ok(bytes[from..to].to_vec());
    }
    Ok(bytes)
}

/// The window's file pickers, passed to `mount` as `options.pickFile(purpose, extensions)` and
/// `options.pickSave(purpose, name, extensions)`: promises of an absolute path, or null when the
/// user cancelled. The window shows the files of the interface's workspace; the save picker
/// takes a name (the app's suggestion first), can make a folder and asks before replacing.
/// `options.opened(path)` tells the window the document's file is now `path` (its first save,
/// Save As, File › Open), so the window's tab follows it.
#[derive(Clone)]
pub struct Picker {
    open: Option<js_sys::Function>,
    save: Option<js_sys::Function>,
    opened: Option<js_sys::Function>,
}

impl Picker {
    /// `options.pickFile`, `options.pickSave` and `options.opened`, if the window gave them.
    pub fn from_options(options: &JsValue) -> Self {
        let get = |name: &str| {
            js_sys::Reflect::get(options, &JsValue::from_str(name))
                .ok()
                .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        };
        Self {
            open: get("pickFile"),
            save: get("pickSave"),
            opened: get("opened"),
        }
    }

    /// Tells the window the open document's file is now `path` (absolute).
    pub fn opened(&self, path: &str) {
        if let Some(f) = &self.opened {
            let _ = f.call1(&JsValue::NULL, &JsValue::from_str(path));
        }
    }

    /// Whether the window can pick a file to open.
    pub fn available(&self) -> bool {
        self.open.is_some()
    }

    /// Whether the window can ask where to save.
    pub fn can_save(&self) -> bool {
        self.save.is_some()
    }

    /// Asks the window for a file; `None` when cancelled or there is no picker.
    pub async fn pick(&self, purpose: &str, extensions: &[&str]) -> Option<String> {
        let f = self.open.as_ref()?;
        let exts: js_sys::Array = extensions.iter().map(|e| JsValue::from_str(e)).collect();
        let promise = f
            .call2(&JsValue::NULL, &JsValue::from_str(purpose), &exts)
            .ok()?;
        let promise: js_sys::Promise = promise.dyn_into().ok()?;
        JsFuture::from(promise).await.ok()?.as_string()
    }

    /// Asks the window where to save a file the app would name `name` (`purpose`: `document`
    /// for Save As, `export`, `copy`); `None` when cancelled or there is no save picker.
    pub async fn pick_save(
        &self,
        purpose: &str,
        name: &str,
        extensions: &[&str],
    ) -> Option<String> {
        let f = self.save.as_ref()?;
        let exts: js_sys::Array = extensions.iter().map(|e| JsValue::from_str(e)).collect();
        let promise = f
            .call3(
                &JsValue::NULL,
                &JsValue::from_str(purpose),
                &JsValue::from_str(crate::file_name(name)),
                &exts,
            )
            .ok()?;
        let promise: js_sys::Promise = promise.dyn_into().ok()?;
        JsFuture::from(promise).await.ok()?.as_string()
    }
}

/// How long to wait before connecting again after loagentd dropped the link.
const RECONNECT_MS: i32 = 2000;

struct LinkState {
    url: String,
    socket: RefCell<Option<WebSocket>>,
    incoming: RefCell<VecDeque<String>>,
    wake: Box<dyn Fn()>,
    closed: Cell<bool>,
}

/// The connection back to loagentd. Requests arrive as text frames and wait in a queue until
/// the app's frame takes them ([`Link::take`]); `wake` asks for that frame. When loagentd goes
/// away (restarts), the link connects again until it is closed.
#[derive(Clone)]
pub struct Link(Rc<LinkState>);

impl Link {
    pub fn connect(opts: &Options, wake: impl Fn() + 'static) -> Self {
        let link = Self(Rc::new(LinkState {
            url: opts.link_url(),
            socket: RefCell::new(None),
            incoming: RefCell::new(VecDeque::new()),
            wake: Box::new(wake),
            closed: Cell::new(false),
        }));
        link.open();
        link
    }

    fn open(&self) {
        if self.0.closed.get() {
            return;
        }
        let socket = match WebSocket::new(&self.0.url) {
            Ok(s) => s,
            Err(e) => {
                log::error!("loagent link: {}", js(e));
                self.retry();
                return;
            }
        };
        let state = Rc::downgrade(&self.0);
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if let (Some(state), Some(text)) = (state.upgrade(), event.data().as_string()) {
                state.incoming.borrow_mut().push_back(text);
                (state.wake)();
            }
        });
        socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        on_message.forget();
        let me = Rc::downgrade(&self.0);
        let on_close = Closure::<dyn FnMut()>::new(move || {
            if let Some(state) = me.upgrade() {
                log::warn!("loagent link closed");
                Link(state).retry();
            }
        });
        socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        on_close.forget();
        *self.0.socket.borrow_mut() = Some(socket);
    }

    fn retry(&self) {
        if self.0.closed.get() {
            return;
        }
        let me = Rc::downgrade(&self.0);
        let again = Closure::once_into_js(move || {
            if let Some(state) = me.upgrade() {
                Link(state).open();
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                again.unchecked_ref(),
                RECONNECT_MS,
            );
        }
    }

    /// The requests that arrived since the last call.
    pub fn take(&self) -> Vec<String> {
        self.0.incoming.borrow_mut().drain(..).collect()
    }

    /// Sends one message (a JSON-RPC response or notification).
    pub fn send(&self, text: &str) {
        if let Some(socket) = self.0.socket.borrow().as_ref()
            && let Err(e) = socket.send_with_str(text)
        {
            log::warn!("loagent link: cannot send: {}", js(e));
        }
    }

    /// Tells loagentd this interface is in front: the agent's calls for its app and workspace
    /// come here rather than to another open one.
    pub fn focus(&self) {
        self.send(r#"{"jsonrpc":"2.0","method":"loagent/focus"}"#);
    }

    /// Disconnects for good.
    pub fn close(&self) {
        self.0.closed.set(true);
        if let Some(socket) = self.0.socket.borrow_mut().take() {
            socket.set_onclose(None);
            let _ = socket.close();
        }
    }
}
