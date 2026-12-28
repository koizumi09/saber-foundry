// Persistent invocation session ABI for Rust nodes.
//
// The worker support source is concatenated into the generated node harness,
// so these items are in scope inside the user's node module (via
// `use super::*`).  Users write:
//
//     fn node_name(inbox: &mut Inbox, ...declared inputs...) -> ... {
//         ...
//     }
//
// `Inbox::recv` blocks the node's own loop thread, `Inbox::try_recv` is
// non-blocking, and `Inbox::set_wakeup` installs a signal-only callback that
// runs on the worker's I/O reader thread whenever a message arrives.  The
// wakeup callback must only signal (never block or handle the message).
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

type __SaberSharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

const __SABER_SESSION_FRAME_TRIGGER: u32 = 1;
const __SABER_SESSION_FRAME_REPLY: u32 = 2;
const __SABER_SESSION_FRAME_COMPLETE: u32 = 3;
const __SABER_SESSION_FRAME_CANCEL: u32 = 4;
const __SABER_SESSION_FRAME_CLOSE: u32 = 5;

struct __SaberMessageContext {
    output: __SaberSharedWriter,
    output_pins: &'static [(&'static str, &'static __SaberType)],
    node_name: String,
}

struct __SaberInboxState {
    queue: VecDeque<Message>,
    closed: bool,
    wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct __SaberInboxInner {
    state: Mutex<__SaberInboxState>,
    condvar: Condvar,
}

impl __SaberInboxInner {
    fn enqueue(&self, message: Message) {
        let callback = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.queue.push_back(message);
            state.wakeup.clone()
        };
        self.condvar.notify_all();
        if let Some(callback) = callback {
            let outcome = catch_unwind(AssertUnwindSafe(|| callback()));
            if outcome.is_err() {
                eprintln!("saber rust worker: inbox wakeup callback panicked");
            }
        }
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.closed = true;
        self.condvar.notify_all();
    }
}

/// Cloneable reader-side handle used by the worker's I/O thread.
struct __SaberInboxHandle {
    inner: Arc<__SaberInboxInner>,
}

impl __SaberInboxHandle {
    fn enqueue(&self, message: Message) {
        self.inner.enqueue(message);
    }

    fn close(&self) {
        self.inner.close();
    }
}

/// Blocking/non-blocking message inbox for a persistent Rust node.
///
/// `recv()` blocks the node's own loop thread until the next trigger message
/// arrives; it returns `None` once the session has been closed/cancelled.
/// `try_recv()` returns the next queued message without blocking.
pub struct Inbox {
    inner: Arc<__SaberInboxInner>,
}

impl Inbox {
    fn new() -> Self {
        Self {
            inner: Arc::new(__SaberInboxInner {
                state: Mutex::new(__SaberInboxState {
                    queue: VecDeque::new(),
                    closed: false,
                    wakeup: None,
                }),
                condvar: Condvar::new(),
            }),
        }
    }

    fn handle(&self) -> __SaberInboxHandle {
        __SaberInboxHandle {
            inner: self.inner.clone(),
        }
    }

    /// Block the node's loop thread until the next message arrives, or return
    /// `None` when the inbox has been closed.
    pub fn recv(&self) -> Option<Message> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if let Some(message) = state.queue.pop_front() {
                return Some(message);
            }
            if state.closed {
                return None;
            }
            state = self
                .inner
                .condvar
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Return the next queued message without blocking.
    pub fn try_recv(&self) -> Option<Message> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.queue.pop_front()
    }

    /// Register a notification invoked on the worker's I/O reader thread when
    /// a message arrives.  The callback must only signal and must not block or
    /// handle the message itself; drain messages with `try_recv()`.
    pub fn set_wakeup<F>(&mut self, callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.wakeup = Some(Arc::new(callback));
    }

    /// Remove any registered wakeup callback.
    pub fn clear_wakeup(&mut self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.wakeup = None;
    }
}

/// One persistent session trigger message delivered to a node.
pub struct Message {
    /// Opaque trigger/request id used to correlate replies.
    pub id: u64,
    /// Operation ID taken from the declared `op` input pin, or `SaberValue::Null`
    /// when the node has no `op` pin (or its value is null).
    pub op: SaberValue,
    /// All pinned input values by pin name.
    pub inputs: HashMap<String, SaberValue>,
    /// All pinned input values in declared pin order.
    pub args: Vec<SaberValue>,
    ctx: Arc<__SaberMessageContext>,
    replied: AtomicBool,
}

impl Message {
    /// Look up a pinned input value by name.
    pub fn input_value(&self, name: &str) -> Option<&SaberValue> {
        self.inputs.get(name)
    }

    /// Look up and convert a pinned input value by name.
    pub fn input<T: FromSaberValue>(&self, name: &str) -> Result<T, String> {
        match self.inputs.get(name) {
            Some(value) => T::from_saber_value(value, &format!("input '{name}'")),
            None => Err(format!(
                "message {} has no input pin '{name}'",
                self.id
            )),
        }
    }

    /// Look up a positional input value by pin ordinal.
    pub fn arg_value(&self, index: usize) -> Option<&SaberValue> {
        self.args.get(index)
    }

    /// Look up and convert a positional input value by pin ordinal.
    pub fn arg<T: FromSaberValue>(&self, index: usize) -> Result<T, String> {
        match self.args.get(index) {
            Some(value) => T::from_saber_value(value, &format!("input #{index}")),
            None => Err(format!(
                "message {} has no input at position {index}",
                self.id
            )),
        }
    }

    /// Reply to this trigger with values matching the node's output contract
    /// (single value, tuple for multiple outputs, or `()` for none).
    pub fn reply<T: IntoOutputs>(&self, value: T) {
        if self.replied.swap(true, Ordering::SeqCst) {
            panic!("message {} has already been replied to", self.id);
        }
        let values = value.into_outputs();
        match __saber_encode_payload(&values, self.ctx.output_pins, "output") {
            Ok(encoded) => {
                let frame = __encode_session_frame(
                    __SABER_SESSION_FRAME_REPLY,
                    self.id,
                    &encoded,
                    0,
                    "",
                    "",
                    "",
                    "",
                );
                __saber_write_raw_frame(&self.ctx.output, &frame);
            }
            Err(message) => {
                let frame = __encode_session_frame(
                    __SABER_SESSION_FRAME_REPLY,
                    self.id,
                    &[],
                    1,
                    "NodePayloadError",
                    "output.type_mismatch",
                    &message,
                    "TypeError",
                );
                __saber_write_raw_frame(&self.ctx.output, &frame);
            }
        }
    }

    /// Fail this trigger as a catchable handler failure (`invocation` /
    /// `handler.error`).  The persistent session keeps running.
    pub fn fail(&self, message: impl Into<String>) {
        if self.replied.swap(true, Ordering::SeqCst) {
            panic!("message {} has already been replied to", self.id);
        }
        let text = message.into();
        let frame = __encode_session_frame(
            __SABER_SESSION_FRAME_REPLY,
            self.id,
            &[],
            1,
            "HandlerError",
            "handler.error",
            &text,
            &text,
        );
        __saber_write_raw_frame(&self.ctx.output, &frame);
    }
}

fn __saber_send_reply_error(
    output: &__SaberSharedWriter,
    id: u64,
    error_type: &str,
    code: &str,
    message: &str,
    stack: &str,
) {
    let frame = __encode_session_frame(
        __SABER_SESSION_FRAME_REPLY,
        id,
        &[],
        1,
        error_type,
        code,
        message,
        stack,
    );
    __saber_write_raw_frame(output, &frame);
}

/// Convert one canonical `SaberValue` into a typed Rust value.
pub trait FromSaberValue: Sized {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String>;
}

impl FromSaberValue for SaberValue {
    fn from_saber_value(value: &SaberValue, _path: &str) -> Result<Self, String> {
        Ok(value.clone())
    }
}
impl FromSaberValue for bool {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String> {
        __saber_as_bool(value, path)
    }
}
impl FromSaberValue for i64 {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String> {
        __saber_as_i64(value, path)
    }
}
impl FromSaberValue for f64 {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String> {
        __saber_as_f64(value, path)
    }
}
impl FromSaberValue for String {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String> {
        __saber_as_string(value, path)
    }
}
impl FromSaberValue for Vec<u8> {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String> {
        __saber_as_bytes(value, path)
    }
}
impl<T: FromSaberValue> FromSaberValue for Vec<T> {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String> {
        __saber_as_list(value, path, |item, item_path| {
            T::from_saber_value(item, item_path)
        })
    }
}
impl<T: FromSaberValue> FromSaberValue for HashMap<String, T> {
    fn from_saber_value(value: &SaberValue, path: &str) -> Result<Self, String> {
        __saber_as_map(value, path, |item, item_path| {
            T::from_saber_value(item, item_path)
        })
    }
}

/// Convert one Rust value into a canonical `SaberValue` for replies.
pub trait IntoOutputValue {
    fn into_output_value(self) -> SaberValue;
}

impl IntoOutputValue for bool {
    fn into_output_value(self) -> SaberValue {
        SaberValue::Bool(self)
    }
}
impl IntoOutputValue for i64 {
    fn into_output_value(self) -> SaberValue {
        SaberValue::Int(self)
    }
}
impl IntoOutputValue for f64 {
    fn into_output_value(self) -> SaberValue {
        SaberValue::Float(self)
    }
}
impl IntoOutputValue for String {
    fn into_output_value(self) -> SaberValue {
        SaberValue::String(self)
    }
}
impl<'a> IntoOutputValue for &'a str {
    fn into_output_value(self) -> SaberValue {
        SaberValue::String(self.to_string())
    }
}
impl IntoOutputValue for Vec<u8> {
    fn into_output_value(self) -> SaberValue {
        SaberValue::Bytes(self)
    }
}
impl IntoOutputValue for SaberValue {
    fn into_output_value(self) -> SaberValue {
        self
    }
}
impl<T: IntoOutputValue> IntoOutputValue for Vec<T> {
    fn into_output_value(self) -> SaberValue {
        SaberValue::List(self.into_iter().map(IntoOutputValue::into_output_value).collect())
    }
}
impl<T: IntoOutputValue> IntoOutputValue for HashMap<String, T> {
    fn into_output_value(self) -> SaberValue {
        let mut result = HashMap::new();
        for (key, value) in self {
            result.insert(key, value.into_output_value());
        }
        SaberValue::Map(result)
    }
}

/// Convert a reply/return value into an ordered list of output pin values.
///
/// Implemented for `()` (no outputs), single canonical values, and tuples up
/// to arity 8 (multiple outputs).
pub trait IntoOutputs {
    fn into_outputs(self) -> Vec<SaberValue>;
}

impl IntoOutputs for () {
    fn into_outputs(self) -> Vec<SaberValue> {
        Vec::new()
    }
}

impl<T: IntoOutputValue> IntoOutputs for T {
    fn into_outputs(self) -> Vec<SaberValue> {
        vec![self.into_output_value()]
    }
}

macro_rules! __saber_into_outputs_tuple {
    ($($name:ident),+) => {
        impl<$($name: IntoOutputValue),+> IntoOutputs for ($($name,)+) {
            fn into_outputs(self) -> Vec<SaberValue> {
                #[allow(non_snake_case)]
                let ($($name,)+) = self;
                vec![$($name.into_output_value()),+]
            }
        }
    };
}

__saber_into_outputs_tuple!(A);
__saber_into_outputs_tuple!(A, B);
__saber_into_outputs_tuple!(A, B, C);
__saber_into_outputs_tuple!(A, B, C, D);
__saber_into_outputs_tuple!(A, B, C, D, E);
__saber_into_outputs_tuple!(A, B, C, D, E, F);
__saber_into_outputs_tuple!(A, B, C, D, E, F, G);
__saber_into_outputs_tuple!(A, B, C, D, E, F, G, H);

/// Entry point used by the generated harness to launch a persistent session.
fn __saber_run_persistent_session<P>(
    request_id: u64,
    first_inputs: Vec<u8>,
    mut input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
    node_name: &str,
    input_pins: &'static [(&'static str, &'static __SaberType)],
    output_pins: &'static [(&'static str, &'static __SaberType)],
    persistent_dispatch: P,
) -> i32
where
    P: Fn(&mut Inbox, &[u8]) -> Result<Vec<u8>, (u8, String, String)>,
{
    let shared_output: __SaberSharedWriter = Arc::new(Mutex::new(output));
    let context = Arc::new(__SaberMessageContext {
        output: shared_output.clone(),
        output_pins,
        node_name: node_name.to_string(),
    });
    let mut inbox = Inbox::new();
    let handle = inbox.handle();
    let reader_output = shared_output.clone();
    thread::spawn(move || {
        loop {
            let frame_bytes = match __read_session_frame_bytes(&mut input) {
                Ok(Some(bytes)) => bytes,
                _ => break,
            };
            let frame = match __decode_session_frame(&frame_bytes) {
                Ok(frame) => frame,
                Err(_) => break,
            };
            if frame.protocol_version != __SABER_WORKER_PROTOCOL_VERSION {
                break;
            }
            if frame.kind == __SABER_SESSION_FRAME_TRIGGER {
                let op = if frame.op.is_empty() {
                    Ok(SaberValue::Null)
                } else {
                    __decode_saber_any(&frame.op, "op", 0)
                };
                let op = match op {
                    Ok(value) => value,
                    Err(message) => {
                        __saber_send_reply_error(
                            &reader_output,
                            frame.id,
                            "DecodeError",
                            "type.mismatch",
                            &message,
                            &message,
                        );
                        continue;
                    }
                };
                let args = match __saber_decode_payload(&frame.inputs, input_pins, "input") {
                    Ok(args) => args,
                    Err(message) => {
                        __saber_send_reply_error(
                            &reader_output,
                            frame.id,
                            "DecodeError",
                            "type.mismatch",
                            &message,
                            &message,
                        );
                        continue;
                    }
                };
                let mut inputs_map = HashMap::new();
                for ((name, _spec), value) in input_pins.iter().zip(args.iter()) {
                    inputs_map.insert((*name).to_string(), value.clone());
                }
                let message = Message {
                    id: frame.id,
                    op,
                    inputs: inputs_map,
                    args,
                    ctx: context.clone(),
                    replied: AtomicBool::new(false),
                };
                handle.enqueue(message);
            } else if frame.kind == __SABER_SESSION_FRAME_CANCEL
                || frame.kind == __SABER_SESSION_FRAME_CLOSE
            {
                break;
            }
        }
        handle.close();
    });

    let outcome = catch_unwind(AssertUnwindSafe(|| {
        persistent_dispatch(&mut inbox, &first_inputs)
    }));
    let frame = match outcome {
        Ok(Ok(outputs)) => __encode_session_frame(
            __SABER_SESSION_FRAME_COMPLETE,
            request_id,
            &outputs,
            0,
            "",
            "",
            "",
            "",
        ),
        Ok(Err((status, error_type, message))) => {
            let stack = if error_type == "NodePayloadError" {
                "TypeError".to_string()
            } else {
                message.clone()
            };
            __encode_session_frame(
                __SABER_SESSION_FRAME_COMPLETE,
                request_id,
                &[],
                status as i32,
                &error_type,
                "",
                &message,
                &stack,
            )
        }
        Err(payload) => {
            let message = if let Some(text) = payload.downcast_ref::<&str>() {
                (*text).to_string()
            } else if let Some(text) = payload.downcast_ref::<String>() {
                text.clone()
            } else {
                "panic".to_string()
            };
            __encode_session_frame(
                __SABER_SESSION_FRAME_COMPLETE,
                request_id,
                &[],
                1,
                "panic",
                "",
                &message,
                &message,
            )
        }
    };
    if __saber_write_raw_frame(&shared_output, &frame) {
        0
    } else {
        1
    }
}
