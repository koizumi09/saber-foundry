// Event-component session ABI for Rust nodes.
//
// The worker support source is concatenated into the generated node harness,
// so these items are in scope inside the user's node module (via
// `use super::*`). Component scripts use:
//
//     fn node_name(ctx: &mut ComponentContext) -> DefaultOutputs {
//         while let Some(command) = ctx.recv() {
//             let items: Vec<i64> = command.typed_queue("commands")?;
//             ctx.emit("clicked", value)?;
//         }
//         ...
//     }
//
// `ctx.recv()` blocks the component's own loop thread until the next command
// arrives, `ctx.try_recv()` is non-blocking, and `ctx.set_wakeup(cb)` installs
// a signal-only callback invoked on the worker's reader thread. The wakeup
// callback must only signal (never block or handle the frame). A body return
// completes the component and maps to exec output 0 (the default/end group).
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

type __SaberSharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

const __SABER_SESSION_FRAME_COMMAND: u32 = 1;
const __SABER_SESSION_FRAME_EVENT: u32 = 2;
const __SABER_SESSION_FRAME_COMPLETE: u32 = 3;
const __SABER_SESSION_FRAME_CANCEL: u32 = 4;
const __SABER_SESSION_FRAME_CLOSE: u32 = 5;

struct __SaberComponentState {
    queue: VecDeque<Command>,
    closed: bool,
    wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct __SaberComponentInner {
    state: Mutex<__SaberComponentState>,
    condvar: Condvar,
    output: __SaberSharedWriter,
    output_groups: &'static [&'static [(&'static str, &'static __SaberType)]],
    exec_out_names: &'static [&'static str],
    node_name: String,
}

impl __SaberComponentInner {
    fn enqueue(&self, command: Command) {
        let callback = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.queue.push_back(command);
            state.wakeup.clone()
        };
        self.condvar.notify_all();
        if let Some(callback) = callback {
            let outcome = catch_unwind(AssertUnwindSafe(|| callback()));
            if outcome.is_err() {
                eprintln!("saber rust worker: component wakeup callback panicked");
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

/// Drained queue batches delivered with one exec-in command.
#[derive(Clone, Debug)]
pub struct QueueBatch {
    pub pin_name: String,
    pub pin_ordinal: u32,
    pub items: Vec<SaberValue>,
    pub closed: bool,
}

impl QueueBatch {
    /// Convert every canonical item in the batch to a typed Rust value.
    pub fn typed<T: FromSaberValue>(&self) -> Result<Vec<T>, String> {
        let mut values = Vec::with_capacity(self.items.len());
        for (index, item) in self.items.iter().enumerate() {
            values.push(T::from_saber_value(
                item,
                &format!("queue '{}' item[{index}]", self.pin_name),
            )?);
        }
        Ok(values)
    }
}

/// One host -> component exec-in command with drained queue batches and
/// regular input values.
#[derive(Clone, Debug)]
pub struct Command {
    pub exec_in: u32,
    pub exec_in_name: String,
    pub queues: HashMap<String, QueueBatch>,
    pub inputs: HashMap<String, SaberValue>,
    pub args: Vec<SaberValue>,
}

impl Command {
    pub fn queue(&self, name: &str) -> Option<&QueueBatch> {
        self.queues.get(name)
    }

    pub fn typed_queue<T: FromSaberValue>(&self, name: &str) -> Result<Vec<T>, String> {
        match self.queues.get(name) {
            Some(batch) => batch.typed::<T>(),
            None => Err(format!(
                "command '{}' has no queue input pin '{}'",
                self.exec_in_name, name
            )),
        }
    }

    pub fn input_value(&self, name: &str) -> Option<&SaberValue> {
        self.inputs.get(name)
    }

    pub fn input<T: FromSaberValue>(&self, name: &str) -> Result<T, String> {
        match self.inputs.get(name) {
            Some(value) => T::from_saber_value(value, &format!("input '{name}'")),
            None => Err(format!(
                "command '{}' has no input pin '{name}'",
                self.exec_in_name
            )),
        }
    }

    pub fn arg_value(&self, index: usize) -> Option<&SaberValue> {
        self.args.get(index)
    }

    pub fn arg<T: FromSaberValue>(&self, index: usize) -> Result<T, String> {
        match self.args.get(index) {
            Some(value) => T::from_saber_value(value, &format!("input #{index}")),
            None => Err(format!(
                "command '{}' has no input at position {index}",
                self.exec_in_name
            )),
        }
    }
}

/// Context capability for long-lived event/component Rust nodes.
pub struct ComponentContext {
    inner: Arc<__SaberComponentInner>,
}

impl ComponentContext {
    fn new(
        output: __SaberSharedWriter,
        output_groups: &'static [&'static [(&'static str, &'static __SaberType)]],
        exec_out_names: &'static [&'static str],
        node_name: &str,
    ) -> Self {
        Self {
            inner: Arc::new(__SaberComponentInner {
                state: Mutex::new(__SaberComponentState {
                    queue: VecDeque::new(),
                    closed: false,
                    wakeup: None,
                }),
                condvar: Condvar::new(),
                output,
                output_groups,
                exec_out_names,
                node_name: node_name.to_string(),
            }),
        }
    }

    fn enqueue(&self, command: Command) {
        self.inner.enqueue(command);
    }

    fn close(&self) {
        self.inner.close();
    }

    /// Block the component body until the next command arrives, or return
    /// `None` when the session has been closed/cancelled.
    pub fn recv(&self) -> Option<Command> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if let Some(command) = state.queue.pop_front() {
                return Some(command);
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

    /// Return the next queued command without blocking.
    pub fn try_recv(&self) -> Option<Command> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.queue.pop_front()
    }

    /// Register a notification invoked on the worker's reader thread when a
    /// command arrives. The callback must only signal; drain with `try_recv`.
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

    pub fn clear_wakeup(&mut self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.wakeup = None;
    }

    /// Resolve a named exec-out event, falling back to `outN` ordinals.
    pub fn resolve_event(&self, event: &str) -> Result<u32, String> {
        if let Some(index) = self
            .inner
            .exec_out_names
            .iter()
            .position(|name| *name == event)
        {
            if index < self.inner.output_groups.len() {
                return Ok(index as u32);
            }
        }
        if let Some(rest) = event.strip_prefix("out") {
            if let Ok(ordinal) = rest.parse::<u32>() {
                if (ordinal as usize) < self.inner.output_groups.len()
                    && (self.inner.exec_out_names.is_empty()
                        || (ordinal as usize) < self.inner.exec_out_names.len()
                        || self.inner.exec_out_names.len() == self.inner.output_groups.len())
                {
                    return Ok(ordinal);
                }
            }
        }
        if let Ok(ordinal) = event.parse::<u32>() {
            if (ordinal as usize) < self.inner.output_groups.len() {
                return Ok(ordinal);
            }
        }
        Err(format!(
            "node '{}' has no exec-out event named '{}'",
            self.inner.node_name, event
        ))
    }

    /// Emit a named exec-out event with values for its owned data outputs.
    pub fn emit<T: IntoOutputs>(&self, event: &str, value: T) -> Result<(), String> {
        let ordinal = self.resolve_event(event)?;
        self.emit_at(ordinal, value)
    }

    /// Emit the event for exec-output `ordinal` with its owned output values.
    pub fn emit_at<T: IntoOutputs>(&self, ordinal: u32, value: T) -> Result<(), String> {
        let Some(group_pins) = self.inner.output_groups.get(ordinal as usize) else {
            return Err(format!(
                "node '{}' has no exec output at ordinal {ordinal}",
                self.inner.node_name
            ));
        };
        let values = value.into_outputs();
        let encoded = __saber_encode_payload(&values, group_pins, "output")?;
        let name = self
            .inner
            .exec_out_names
            .get(ordinal as usize)
            .copied()
            .unwrap_or("");
        let frame = __encode_session_frame(
            __SABER_SESSION_FRAME_EVENT,
            ordinal,
            name,
            &[],
            &encoded,
            0,
            "",
            "",
            "",
            "",
        );
        if __saber_write_raw_frame(&self.inner.output, &frame) {
            Ok(())
        } else {
            Err("failed to write event frame".to_string())
        }
    }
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

/// Convert one Rust value into a canonical `SaberValue` for outputs/events.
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
impl IntoOutputValue for i32 {
    fn into_output_value(self) -> SaberValue {
        SaberValue::Int(self as i64)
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
impl IntoOutputValue for &str {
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

/// Convert a return/emit value into an ordered list of output pin values.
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

/// Entry point used by the generated harness to launch an event-component session.
#[allow(clippy::too_many_arguments)]
fn __saber_run_component_session<C>(
    input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
    node_name: &str,
    input_pins: &'static [(&'static str, &'static __SaberType)],
    exec_out_names: &'static [&'static str],
    output_groups: &'static [&'static [(&'static str, &'static __SaberType)]],
    component_start: C,
) -> i32
where
    C: Fn(&mut ComponentContext) -> Result<Vec<u8>, (u8, String, String)>,
{
    let shared_output: __SaberSharedWriter = Arc::new(Mutex::new(output));
    let mut ctx = ComponentContext::new(
        shared_output.clone(),
        output_groups,
        exec_out_names,
        node_name,
    );
    let context = ctx.inner.clone();
    let reader_output = shared_output.clone();
    let reader_node_name = node_name.to_string();
    let mut input = input;
    thread::spawn(move || {
        #[allow(clippy::while_let_loop)]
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
            if frame.kind == __SABER_SESSION_FRAME_COMMAND {
                let mut queues = HashMap::new();
                let mut decode_error: Option<String> = None;
                for incoming in &frame.queues {
                    let mut items = Vec::with_capacity(incoming.items.len());
                    for (index, bytes) in incoming.items.iter().enumerate() {
                        match __decode_saber_any(
                            bytes,
                            &format!("queue '{}' item[{index}]", incoming.pin_name),
                            0,
                        ) {
                            Ok(value) => items.push(value),
                            Err(message) => {
                                decode_error = Some(message);
                                break;
                            }
                        }
                    }
                    if decode_error.is_some() {
                        break;
                    }
                    queues.insert(
                        incoming.pin_name.clone(),
                        QueueBatch {
                            pin_name: incoming.pin_name.clone(),
                            pin_ordinal: incoming.pin_ordinal,
                            items,
                            closed: incoming.closed,
                        },
                    );
                }
                if decode_error.is_none() {
                    match __saber_decode_payload(&frame.payload, input_pins, "input") {
                        Ok(args) => {
                            let mut inputs_map = HashMap::new();
                            for ((name, _spec), value) in input_pins.iter().zip(args.iter()) {
                                inputs_map.insert((*name).to_string(), value.clone());
                            }
                            let command = Command {
                                exec_in: frame.exec_ordinal,
                                exec_in_name: frame.exec_name.clone(),
                                queues,
                                inputs: inputs_map,
                                args,
                            };
                            let _ = &reader_node_name;
                            context.enqueue(command);
                        }
                        Err(message) => decode_error = Some(message),
                    }
                }
                if let Some(message) = decode_error {
                    let frame = __encode_session_frame(
                        __SABER_SESSION_FRAME_COMPLETE,
                        0,
                        "",
                        &[],
                        &[],
                        2,
                        "DecodeError",
                        "type.mismatch",
                        &message,
                        &message,
                    );
                    __saber_write_raw_frame(&reader_output, &frame);
                    context.close();
                    break;
                }
            } else if frame.kind == __SABER_SESSION_FRAME_CANCEL
                || frame.kind == __SABER_SESSION_FRAME_CLOSE
            {
                break;
            }
        }
        context.close();
    });

    let outcome = catch_unwind(AssertUnwindSafe(|| component_start(&mut ctx)));
    let frame = match outcome {
        Ok(Ok(outputs)) => __encode_session_frame(
            __SABER_SESSION_FRAME_COMPLETE,
            0,
            "",
            &[],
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
                0,
                "",
                &[],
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
                0,
                "",
                &[],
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

