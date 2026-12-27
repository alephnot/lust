//! Browser game host runtime callable from Lust's typed extern FFI.
//!
//! The crate owns DOM event listener registration, requestAnimationFrame
//! scheduling, status/title updates, canvas sizing, and small WebAudio blips.
//! Native targets receive explicit no-op fallbacks so the same Lust modules
//! type-check and headless rendering tests can run without pretending input
//! exists.

use std::cell::RefCell;

#[cfg(target_arch = "wasm32")]
use std::rc::Rc;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::closure::Closure;

#[derive(Default)]
struct HostState {
    error: String,
}

thread_local! {
    static HOST: RefCell<HostState> = RefCell::new(HostState::default());
}

fn set_error(message: impl Into<String>) {
    HOST.with(|host| host.borrow_mut().error = message.into());
}

#[allow(dead_code)]
fn clear_error() {
    set_error("");
}

/// Most recent game-host error, or the empty string after a successful call.
pub fn last_error() -> String {
    HOST.with(|host| host.borrow().error.clone())
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use std::collections::{HashMap, HashSet};

    type RafCallback = Rc<RefCell<dyn FnMut(f64)>>;
    type RafClosure = Closure<dyn FnMut(f64)>;
    type ResizeObserverSlot = (web_sys::ResizeObserver, Closure<dyn FnMut(js_sys::Array)>);

    #[derive(Clone)]
    struct PointerState {
        x: f64,
        y: f64,
        pressure: f32,
        kind: String,
        primary: bool,
        down: bool,
    }

    #[derive(Default)]
    pub struct InputState {
        down: HashSet<String>,
        pressed: HashSet<String>,
        mouse_x: f64,
        mouse_y: f64,
        mouse_buttons: u32,
        pointers: HashMap<i32, PointerState>,
        pointer_order: Vec<i32>,
        installed: bool,
        keydown_closure: Option<Closure<dyn FnMut(web_sys::KeyboardEvent)>>,
        keyup_closure: Option<Closure<dyn FnMut(web_sys::KeyboardEvent)>>,
        mousemove_closure: Option<Closure<dyn FnMut(web_sys::MouseEvent)>>,
        mousedown_closure: Option<Closure<dyn FnMut(web_sys::MouseEvent)>>,
        mouseup_closure: Option<Closure<dyn FnMut(web_sys::MouseEvent)>>,
        pointerdown_closure: Option<Closure<dyn FnMut(web_sys::PointerEvent)>>,
        pointermove_closure: Option<Closure<dyn FnMut(web_sys::PointerEvent)>>,
        pointerup_closure: Option<Closure<dyn FnMut(web_sys::PointerEvent)>>,
        pointercancel_closure: Option<Closure<dyn FnMut(web_sys::PointerEvent)>>,
        pointerout_closure: Option<Closure<dyn FnMut(web_sys::PointerEvent)>>,
        blur_closure: Option<Closure<dyn FnMut(web_sys::Event)>>,
    }

    struct Voice {
        _source: web_sys::AudioBufferSourceNode,
        _gain: web_sys::GainNode,
        _panner: web_sys::StereoPannerNode,
        ends_at: f64,
        looping: bool,
    }

    #[derive(Default)]
    struct MediaState {
        next_handle: u32,
        buffers: HashMap<u32, web_sys::AudioBuffer>,
        voices: HashMap<u32, Voice>,
    }

    #[derive(Default)]
    struct FrameStats {
        frames: u64,
        previous_frame_time: Option<f64>,
        last_interval_ms: f64,
        worst_interval_ms: f64,
        last_cpu_ms: f64,
        total_cpu_ms: f64,
        worst_cpu_ms: f64,
        first_memory_bytes: Option<u64>,
        last_memory_bytes: u64,
        peak_memory_bytes: u64,
    }

    thread_local! {
        pub static INPUT: RefCell<InputState> = RefCell::new(InputState::default());
        static RAF_CALLBACK: RefCell<Option<RafCallback>> = const { RefCell::new(None) };
        static RAF_CLOSURE: RefCell<Option<RafClosure>> = const { RefCell::new(None) };
        static RAF_STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static AUDIO_CONTEXT: RefCell<Option<web_sys::AudioContext>> = const { RefCell::new(None) };
        static MEDIA: RefCell<MediaState> = RefCell::new(MediaState::default());
        static FRAME_STATS: RefCell<FrameStats> = RefCell::new(FrameStats::default());
        static RESIZE_OBSERVER: RefCell<Option<ResizeObserverSlot>> = const { RefCell::new(None) };
        static RESIZE_DIRTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static RESIZE_LAST_W: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
        static RESIZE_LAST_H: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    }

    pub fn window() -> Option<web_sys::Window> {
        web_sys::window()
    }

    fn performance() -> Option<web_sys::Performance> {
        window()?.performance()
    }

    fn audio_context() -> Option<web_sys::AudioContext> {
        AUDIO_CONTEXT.with(|cell| {
            if let Some(context) = cell.borrow().as_ref() {
                return Some(context.clone());
            }
            let context = web_sys::AudioContext::new().ok()?;
            *cell.borrow_mut() = Some(context.clone());
            Some(context)
        })
    }

    /// Browser autoplay policies keep an AudioContext suspended until a user
    /// gesture. Input handlers call this without constructing a context for
    /// games that never use audio; the returned promise is intentionally fire-
    /// and-forget because audio readiness must not block input processing.
    fn resume_audio_from_gesture() {
        AUDIO_CONTEXT.with(|cell| {
            if let Some(context) = cell.borrow().as_ref() {
                let _ = context.resume();
            }
        });
    }

    fn allocate_media_handle() -> u32 {
        MEDIA.with(|media| {
            let mut media = media.borrow_mut();
            media.next_handle = media.next_handle.wrapping_add(1).max(1);
            media.next_handle
        })
    }

    fn prune_finished_voices() {
        let Some(context) = audio_context() else {
            return;
        };
        let now = context.current_time();
        MEDIA.with(|media| {
            media
                .borrow_mut()
                .voices
                .retain(|_, voice| voice.looping || voice.ends_at > now);
        });
    }

    fn wasm_memory_bytes() -> Option<u64> {
        let memory: js_sys::WebAssembly::Memory = wasm_bindgen::memory().dyn_into().ok()?;
        let buffer: js_sys::ArrayBuffer = memory.buffer().dyn_into().ok()?;
        Some(u64::from(buffer.byte_length()))
    }

    fn record_frame(frame_time: f64, cpu_start_ms: f64, cpu_end_ms: f64) {
        FRAME_STATS.with(|stats| {
            let mut stats = stats.borrow_mut();
            if let Some(previous) = stats.previous_frame_time {
                let interval = (frame_time - previous).max(0.0);
                stats.last_interval_ms = interval;
                stats.worst_interval_ms = stats.worst_interval_ms.max(interval);
            }
            stats.previous_frame_time = Some(frame_time);
            let cpu = (cpu_end_ms - cpu_start_ms).max(0.0);
            stats.frames = stats.frames.saturating_add(1);
            stats.last_cpu_ms = cpu;
            stats.total_cpu_ms += cpu;
            stats.worst_cpu_ms = stats.worst_cpu_ms.max(cpu);
            if let Some(bytes) = wasm_memory_bytes() {
                if stats.first_memory_bytes.is_none() {
                    stats.first_memory_bytes = Some(bytes);
                }
                stats.last_memory_bytes = bytes;
                stats.peak_memory_bytes = stats.peak_memory_bytes.max(bytes);
            }
        });
    }

    fn prevent_game_key_default(code: &str) -> bool {
        matches!(
            code,
            "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Space"
        )
    }

    fn pointer_event(event: web_sys::PointerEvent, down: Option<bool>, remove: bool) {
        let id = event.pointer_id();
        INPUT.with(|input| {
            let mut input = input.borrow_mut();
            if remove {
                input.pointers.remove(&id);
                input.pointer_order.retain(|existing| *existing != id);
                return;
            }
            if !input.pointers.contains_key(&id) {
                input.pointer_order.push(id);
            }
            let previous_down = input
                .pointers
                .get(&id)
                .map(|state| state.down)
                .unwrap_or(false);
            input.pointers.insert(
                id,
                PointerState {
                    x: event.client_x() as f64,
                    y: event.client_y() as f64,
                    pressure: event.pressure(),
                    kind: event.pointer_type(),
                    primary: event.is_primary(),
                    down: down.unwrap_or(previous_down),
                },
            );
        });
    }

    pub fn install_input() -> bool {
        let already = INPUT.with(|input| input.borrow().installed);
        if already {
            clear_error();
            return true;
        }
        let Some(window) = window() else {
            set_error("browser window is unavailable");
            return false;
        };

        let keydown = Closure::wrap(Box::new(|event: web_sys::KeyboardEvent| {
            resume_audio_from_gesture();
            let code = event.code();
            if prevent_game_key_default(&code) {
                event.prevent_default();
            }
            INPUT.with(|input| {
                let mut input = input.borrow_mut();
                input.down.insert(code.clone());
                if !event.repeat() {
                    input.pressed.insert(code);
                }
            });
        }) as Box<dyn FnMut(web_sys::KeyboardEvent)>);
        let keyup = Closure::wrap(Box::new(|event: web_sys::KeyboardEvent| {
            let code = event.code();
            if prevent_game_key_default(&code) {
                event.prevent_default();
            }
            INPUT.with(|input| {
                input.borrow_mut().down.remove(&code);
            });
        }) as Box<dyn FnMut(web_sys::KeyboardEvent)>);
        let mousemove = Closure::wrap(Box::new(|event: web_sys::MouseEvent| {
            INPUT.with(|input| {
                let mut input = input.borrow_mut();
                input.mouse_x = event.client_x() as f64;
                input.mouse_y = event.client_y() as f64;
            });
        }) as Box<dyn FnMut(web_sys::MouseEvent)>);
        let mousedown = Closure::wrap(Box::new(|event: web_sys::MouseEvent| {
            resume_audio_from_gesture();
            if let Ok(bit) = u32::try_from(event.button())
                && bit < 32
            {
                INPUT.with(|input| {
                    input.borrow_mut().mouse_buttons |= 1u32 << bit;
                });
            }
        }) as Box<dyn FnMut(web_sys::MouseEvent)>);
        let mouseup = Closure::wrap(Box::new(|event: web_sys::MouseEvent| {
            if let Ok(bit) = u32::try_from(event.button())
                && bit < 32
            {
                INPUT.with(|input| {
                    input.borrow_mut().mouse_buttons &= !(1u32 << bit);
                });
            }
        }) as Box<dyn FnMut(web_sys::MouseEvent)>);
        let pointerdown = Closure::wrap(Box::new(|event: web_sys::PointerEvent| {
            resume_audio_from_gesture();
            if event.pointer_type() == "touch" {
                event.prevent_default();
            }
            pointer_event(event, Some(true), false);
        }) as Box<dyn FnMut(web_sys::PointerEvent)>);
        let pointermove = Closure::wrap(Box::new(|event: web_sys::PointerEvent| {
            pointer_event(event, None, false);
        }) as Box<dyn FnMut(web_sys::PointerEvent)>);
        let pointerup = Closure::wrap(Box::new(|event: web_sys::PointerEvent| {
            pointer_event(event, Some(false), true);
        }) as Box<dyn FnMut(web_sys::PointerEvent)>);
        let pointercancel = Closure::wrap(Box::new(|event: web_sys::PointerEvent| {
            pointer_event(event, Some(false), true);
        }) as Box<dyn FnMut(web_sys::PointerEvent)>);
        let pointerout = Closure::wrap(Box::new(|event: web_sys::PointerEvent| {
            pointer_event(event, None, true);
        }) as Box<dyn FnMut(web_sys::PointerEvent)>);
        let blur = Closure::wrap(Box::new(|_: web_sys::Event| {
            INPUT.with(|input| {
                let mut input = input.borrow_mut();
                input.down.clear();
                input.pressed.clear();
                input.mouse_buttons = 0;
                input.pointers.clear();
                input.pointer_order.clear();
            });
        }) as Box<dyn FnMut(web_sys::Event)>);

        let target: &web_sys::EventTarget = window.as_ref();
        let registrations = [
            ("keydown", keydown.as_ref().unchecked_ref()),
            ("keyup", keyup.as_ref().unchecked_ref()),
            ("mousemove", mousemove.as_ref().unchecked_ref()),
            ("mousedown", mousedown.as_ref().unchecked_ref()),
            ("mouseup", mouseup.as_ref().unchecked_ref()),
            ("pointerdown", pointerdown.as_ref().unchecked_ref()),
            ("pointermove", pointermove.as_ref().unchecked_ref()),
            ("pointerup", pointerup.as_ref().unchecked_ref()),
            ("pointercancel", pointercancel.as_ref().unchecked_ref()),
            ("pointerout", pointerout.as_ref().unchecked_ref()),
            ("blur", blur.as_ref().unchecked_ref()),
        ];
        let mut installed_callbacks: Vec<(&str, js_sys::Function)> = Vec::new();
        for (name, callback) in registrations {
            if target
                .add_event_listener_with_callback_and_bool(name, callback, true)
                .is_err()
            {
                // Roll back the partial installation before the local Closure
                // values drop. Leaving listeners attached to dropped wasm
                // closures would produce dangling callbacks if any one
                // registration failed halfway through setup.
                for (installed_name, installed_callback) in &installed_callbacks {
                    let _ = target.remove_event_listener_with_callback_and_bool(
                        installed_name,
                        installed_callback.as_ref(),
                        true,
                    );
                }
                set_error(format!("failed to install {name} listener"));
                return false;
            }
            installed_callbacks.push((name, (*callback).clone()));
        }
        INPUT.with(|input| {
            let mut input = input.borrow_mut();
            input.installed = true;
            input.keydown_closure = Some(keydown);
            input.keyup_closure = Some(keyup);
            input.mousemove_closure = Some(mousemove);
            input.mousedown_closure = Some(mousedown);
            input.mouseup_closure = Some(mouseup);
            input.pointerdown_closure = Some(pointerdown);
            input.pointermove_closure = Some(pointermove);
            input.pointerup_closure = Some(pointerup);
            input.pointercancel_closure = Some(pointercancel);
            input.pointerout_closure = Some(pointerout);
            input.blur_closure = Some(blur);
        });
        clear_error();
        true
    }

    pub fn key_down(code: &str) -> bool {
        INPUT.with(|input| input.borrow().down.contains(code))
    }

    pub fn key_pressed(code: &str) -> bool {
        INPUT.with(|input| input.borrow().pressed.contains(code))
    }

    pub fn mouse_x() -> f64 {
        INPUT.with(|input| input.borrow().mouse_x)
    }

    pub fn mouse_y() -> f64 {
        INPUT.with(|input| input.borrow().mouse_y)
    }

    pub fn mouse_down(button: u32) -> bool {
        INPUT.with(|input| button < 32 && (input.borrow().mouse_buttons & (1u32 << button)) != 0)
    }

    fn pointer_at(index: u32) -> Option<PointerState> {
        INPUT.with(|input| {
            let input = input.borrow();
            let id = input.pointer_order.get(index as usize)?;
            input.pointers.get(id).cloned()
        })
    }

    pub fn pointer_count() -> u32 {
        INPUT.with(|input| input.borrow().pointer_order.len() as u32)
    }

    pub fn pointer_x(index: u32) -> f64 {
        pointer_at(index).map(|state| state.x).unwrap_or(0.0)
    }

    pub fn pointer_y(index: u32) -> f64 {
        pointer_at(index).map(|state| state.y).unwrap_or(0.0)
    }

    pub fn pointer_down(index: u32) -> bool {
        pointer_at(index).map(|state| state.down).unwrap_or(false)
    }

    pub fn pointer_pressure(index: u32) -> f32 {
        pointer_at(index).map(|state| state.pressure).unwrap_or(0.0)
    }

    pub fn pointer_is_touch(index: u32) -> bool {
        pointer_at(index)
            .map(|state| state.kind == "touch")
            .unwrap_or(false)
    }

    pub fn pointer_is_primary(index: u32) -> bool {
        pointer_at(index)
            .map(|state| state.primary)
            .unwrap_or(false)
    }

    pub fn input_end_frame() {
        INPUT.with(|input| input.borrow_mut().pressed.clear());
    }

    fn schedule_next_frame() -> bool {
        RAF_CLOSURE.with(|cell| {
            let borrowed = cell.borrow();
            let Some(closure) = borrowed.as_ref() else {
                set_error("requestAnimationFrame closure is not installed");
                return false;
            };
            let Some(window) = window() else {
                set_error("browser window is unavailable");
                return false;
            };
            match window.request_animation_frame(closure.as_ref().unchecked_ref()) {
                Ok(_) => true,
                Err(error) => {
                    set_error(format!("requestAnimationFrame failed: {error:?}"));
                    false
                }
            }
        })
    }

    /// Install one persistent JS closure and one Rust callback. The closure
    /// reschedules itself through the thread-local handle, avoiding the common
    /// wasm-bindgen leak of one forgotten Closure per animation frame.
    pub fn raf_start<F: FnMut(f64) + 'static>(callback: F) -> bool {
        if RAF_STARTED.with(|started| started.get()) {
            set_error("requestAnimationFrame loop is already running");
            return false;
        }
        if !install_input() {
            return false;
        }
        let callback: Rc<RefCell<dyn FnMut(f64)>> = Rc::new(RefCell::new(callback));
        RAF_CALLBACK.with(|cell| *cell.borrow_mut() = Some(callback));
        // The JS closure itself is behavior-free: it always dispatches through
        // RAF_CALLBACK. Installing it once means replacing/resetting Rust state
        // can never invalidate a closure already referenced by the browser.
        let needs_closure = RAF_CLOSURE.with(|cell| cell.borrow().is_none());
        if needs_closure {
            let closure = Closure::wrap(Box::new(|time: f64| {
                let cpu_start = performance().map(|perf| perf.now()).unwrap_or(time);
                // Clone the Rc and drop the thread-cell borrow before invoking user
                // code. Holding the outer borrow across arbitrary game logic makes
                // callback replacement/reentrancy a spurious RefCell panic.
                let callback = RAF_CALLBACK.with(|cell| cell.borrow().clone());
                if let Some(callback) = callback {
                    callback.borrow_mut()(time);
                }
                let cpu_end = performance().map(|perf| perf.now()).unwrap_or(cpu_start);
                record_frame(time, cpu_start, cpu_end);
                let _ = schedule_next_frame();
            }) as Box<dyn FnMut(f64)>);
            RAF_CLOSURE.with(|cell| *cell.borrow_mut() = Some(closure));
        }
        if schedule_next_frame() {
            RAF_STARTED.with(|started| started.set(true));
            clear_error();
            true
        } else {
            RAF_CALLBACK.with(|cell| *cell.borrow_mut() = None);
            false
        }
    }

    /// `(drawing_width, drawing_height, origin_x, origin_y, css_width,
    /// css_height, device_pixel_ratio)` for one canvas. Keeping these metrics
    /// together avoids subtly inconsistent input scaling when a canvas is not
    /// viewport-aligned or DPR changes after a monitor drag.
    fn canvas_metrics(canvas_id: &str) -> Option<(u32, u32, f64, f64, f64, f64, f64)> {
        let window = window()?;
        let document = window.document()?;
        let element = document.get_element_by_id(canvas_id)?;
        let rect = element.get_bounding_client_rect();
        let canvas = element.dyn_into::<web_sys::HtmlCanvasElement>().ok()?;
        let dpr = window.device_pixel_ratio().max(1.0);
        let css_width = if rect.width() > 0.0 {
            rect.width()
        } else {
            canvas.client_width().max(1) as f64
        };
        let css_height = if rect.height() > 0.0 {
            rect.height()
        } else {
            canvas.client_height().max(1) as f64
        };
        Some((
            (css_width * dpr).round().max(1.0) as u32,
            (css_height * dpr).round().max(1.0) as u32,
            rect.x(),
            rect.y(),
            css_width,
            css_height,
            dpr,
        ))
    }

    pub fn canvas_size(canvas_id: &str) -> Option<(u32, u32)> {
        canvas_metrics(canvas_id).map(|metrics| (metrics.0, metrics.1))
    }

    /// Fill one caller-provided metrics tuple in a single DOM layout read.
    /// Per-field getters remain useful for one-off probes, but game loops call
    /// this batch API so resize/input scaling does not force seven separate
    /// getBoundingClientRect calculations every frame.
    pub fn canvas_metrics_fill(canvas_id: &str, out: &mut [f64; 7]) -> bool {
        if let Some((width, height, origin_x, origin_y, css_width, css_height, dpr)) =
            canvas_metrics(canvas_id)
        {
            *out = [
                width as f64,
                height as f64,
                origin_x,
                origin_y,
                css_width,
                css_height,
                dpr,
            ];
            clear_error();
            true
        } else {
            out.fill(0.0);
            set_error(format!("canvas '#{canvas_id}' is unavailable"));
            false
        }
    }

    pub fn canvas_origin_x(canvas_id: &str) -> f64 {
        canvas_metrics(canvas_id)
            .map(|metrics| metrics.2)
            .unwrap_or(0.0)
    }

    pub fn canvas_origin_y(canvas_id: &str) -> f64 {
        canvas_metrics(canvas_id)
            .map(|metrics| metrics.3)
            .unwrap_or(0.0)
    }

    pub fn canvas_css_width(canvas_id: &str) -> f64 {
        canvas_metrics(canvas_id)
            .map(|metrics| metrics.4)
            .unwrap_or(0.0)
    }

    pub fn canvas_css_height(canvas_id: &str) -> f64 {
        canvas_metrics(canvas_id)
            .map(|metrics| metrics.5)
            .unwrap_or(0.0)
    }

    pub fn set_status(text: &str) -> bool {
        let Some(window) = window() else {
            set_error("browser window is unavailable");
            return false;
        };
        let Some(document) = window.document() else {
            set_error("browser document is unavailable");
            return false;
        };
        let Some(element) = document.get_element_by_id("lust-status") else {
            set_error("#lust-status element is unavailable");
            return false;
        };
        element.set_text_content(Some(text));
        clear_error();
        true
    }

    pub fn set_title(text: &str) -> bool {
        let Some(window) = window() else {
            set_error("browser window is unavailable");
            return false;
        };
        let Some(document) = window.document() else {
            set_error("browser document is unavailable");
            return false;
        };
        document.set_title(text);
        clear_error();
        true
    }

    pub fn audio_beep(frequency: f32, duration_ms: u32, volume: f32) -> bool {
        if !(frequency.is_finite() && frequency > 0.0) || !(volume.is_finite() && volume >= 0.0) {
            set_error("audio_beep requires positive finite frequency and nonnegative volume");
            return false;
        }
        let context = audio_context();
        let Some(context) = context else {
            set_error("WebAudio AudioContext is unavailable");
            return false;
        };
        let result = (|| -> Result<(), wasm_bindgen::JsValue> {
            let oscillator = context.create_oscillator()?;
            let gain = context.create_gain()?;
            oscillator.frequency().set_value(frequency);
            gain.gain().set_value(volume.clamp(0.0, 1.0));
            oscillator.connect_with_audio_node(&gain)?;
            gain.connect_with_audio_node(&context.destination())?;
            oscillator.start()?;
            oscillator.stop_with_when(context.current_time() + duration_ms as f64 / 1000.0)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                clear_error();
                true
            }
            Err(error) => {
                set_error(format!("audio_beep failed: {error:?}"));
                false
            }
        }
    }

    /// Fetch a URL as bytes for texture, mesh, audio, or user asset loading.
    /// Failures return an empty vector and preserve the precise reason in
    /// `last_error`; an empty successful response clears the error instead.
    pub async fn fetch_bytes(url: String) -> Vec<u8> {
        let Some(window) = window() else {
            set_error("browser window is unavailable");
            return Vec::new();
        };
        let response_value =
            match wasm_bindgen_futures::JsFuture::from(window.fetch_with_str(&url)).await {
                Ok(value) => value,
                Err(error) => {
                    set_error(format!("fetch failed: {error:?}"));
                    return Vec::new();
                }
            };
        let response: web_sys::Response = match response_value.dyn_into() {
            Ok(response) => response,
            Err(error) => {
                set_error(format!("fetch did not return a Response: {error:?}"));
                return Vec::new();
            }
        };
        if !response.ok() {
            set_error(format!(
                "fetch failed with HTTP status {}",
                response.status()
            ));
            return Vec::new();
        }
        let promise = match response.array_buffer() {
            Ok(promise) => promise,
            Err(error) => {
                set_error(format!("response arrayBuffer failed: {error:?}"));
                return Vec::new();
            }
        };
        let buffer = match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(buffer) => buffer,
            Err(error) => {
                set_error(format!("response body decode failed: {error:?}"));
                return Vec::new();
            }
        };
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        clear_error();
        bytes
    }

    /// Decode compressed audio bytes into a reusable immutable buffer handle.
    pub async fn audio_decode(data: Vec<u8>) -> u32 {
        if data.is_empty() {
            set_error("audio_decode requires nonempty encoded audio bytes");
            return 0;
        }
        let Some(context) = audio_context() else {
            set_error("WebAudio AudioContext is unavailable");
            return 0;
        };
        // Uint8Array::from copies the Rust bytes into a fresh ArrayBuffer, so
        // decodeAudioData's transfer/detach semantics cannot affect the caller.
        let array = js_sys::Uint8Array::from(data.as_slice());
        let promise = match context.decode_audio_data(&array.buffer()) {
            Ok(promise) => promise,
            Err(error) => {
                set_error(format!("decodeAudioData failed: {error:?}"));
                return 0;
            }
        };
        let decoded = match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(decoded) => decoded,
            Err(error) => {
                set_error(format!("audio decoding failed: {error:?}"));
                return 0;
            }
        };
        let buffer: web_sys::AudioBuffer = match decoded.dyn_into() {
            Ok(buffer) => buffer,
            Err(error) => {
                set_error(format!(
                    "decodeAudioData returned a non-audio value: {error:?}"
                ));
                return 0;
            }
        };
        let handle = allocate_media_handle();
        MEDIA.with(|media| media.borrow_mut().buffers.insert(handle, buffer));
        clear_error();
        handle
    }

    /// Play a decoded buffer. The returned voice handle can be stopped with
    /// `audio_stop`; one-shot voices are pruned automatically after they end.
    pub fn audio_play(buffer_handle: u32, volume: f32, looping: bool) -> u32 {
        if !(volume.is_finite() && volume >= 0.0) {
            set_error("audio_play requires nonnegative finite volume");
            return 0;
        }
        prune_finished_voices();
        let Some(context) = audio_context() else {
            set_error("WebAudio AudioContext is unavailable");
            return 0;
        };
        let buffer = MEDIA.with(|media| media.borrow().buffers.get(&buffer_handle).cloned());
        let Some(buffer) = buffer else {
            set_error(format!("unknown audio buffer handle {}", buffer_handle));
            return 0;
        };
        let result = (|| -> Result<
            (
                web_sys::AudioBufferSourceNode,
                web_sys::GainNode,
                web_sys::StereoPannerNode,
            ),
            wasm_bindgen::JsValue,
        > {
            let source = context.create_buffer_source()?;
            let gain = context.create_gain()?;
            let panner = web_sys::StereoPannerNode::new(context.as_ref())?;
            source.set_buffer(Some(&buffer));
            source.set_loop(looping);
            gain.gain().set_value(volume.clamp(0.0, 1.0));
            source.connect_with_audio_node(&gain)?;
            gain.connect_with_audio_node(&panner)?;
            panner.connect_with_audio_node(&context.destination())?;
            source.start()?;
            Ok((source, gain, panner))
        })();
        match result {
            Ok((source, gain, panner)) => {
                let handle = allocate_media_handle();
                let ends_at = context.current_time() + buffer.duration();
                MEDIA.with(|media| {
                    media.borrow_mut().voices.insert(
                        handle,
                        Voice {
                            _source: source,
                            _gain: gain,
                            _panner: panner,
                            ends_at,
                            looping,
                        },
                    );
                });
                clear_error();
                handle
            }
            Err(error) => {
                set_error(format!("audio_play failed: {error:?}"));
                0
            }
        }
    }

    /// Release the host's reference to a decoded audio buffer. Voices already
    /// playing keep their browser-internal references; later play calls with
    /// this handle fail deterministically instead of becoming unsafe.
    pub fn audio_destroy_buffer(buffer_handle: u32) -> bool {
        let removed = MEDIA.with(|media| media.borrow_mut().buffers.remove(&buffer_handle));
        if removed.is_some() {
            clear_error();
            true
        } else {
            set_error(format!("unknown audio buffer handle {}", buffer_handle));
            false
        }
    }

    pub fn audio_stop(voice_handle: u32) -> bool {
        let voice = MEDIA.with(|media| media.borrow_mut().voices.remove(&voice_handle));
        let Some(voice) = voice else {
            set_error(format!("unknown audio voice handle {}", voice_handle));
            return false;
        };
        let scheduled: &web_sys::AudioScheduledSourceNode = voice._source.unchecked_ref();
        if let Err(error) = scheduled.stop() {
            set_error(format!("audio_stop failed: {error:?}"));
            return false;
        }
        clear_error();
        true
    }

    pub fn audio_set_voice_gain(voice_handle: u32, volume: f32) -> bool {
        let gain = MEDIA.with(|media| {
            media
                .borrow()
                .voices
                .get(&voice_handle)
                .map(|v| v._gain.clone())
        });
        let Some(gain) = gain else {
            set_error(format!("unknown audio voice handle {}", voice_handle));
            return false;
        };
        gain.gain().set_value(volume.clamp(0.0, 1.0));
        clear_error();
        true
    }

    pub fn audio_set_voice_pan(voice_handle: u32, pan: f32) -> bool {
        if !pan.is_finite() {
            set_error("audio_set_voice_pan requires finite pan in [-1, 1]");
            return false;
        }
        let panner = MEDIA.with(|media| {
            media
                .borrow()
                .voices
                .get(&voice_handle)
                .map(|v| v._panner.clone())
        });
        let Some(panner) = panner else {
            set_error(format!("unknown audio voice handle {}", voice_handle));
            return false;
        };
        panner.pan().set_value(pan.clamp(-1.0, 1.0));
        clear_error();
        true
    }

    pub async fn clipboard_write_text(text: String) -> bool {
        let Some(win) = window() else {
            set_error("no browser window available");
            return false;
        };
        let promise = win.navigator().clipboard().write_text(&text);
        match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(_) => {
                clear_error();
                true
            }
            Err(error) => {
                set_error(format!("clipboard_write_text failed: {error:?}"));
                false
            }
        }
    }

    pub async fn clipboard_read_text() -> String {
        let Some(win) = window() else {
            set_error("no browser window available");
            return String::new();
        };
        let promise = win.navigator().clipboard().read_text();
        match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(value) => {
                clear_error();
                value.as_string().unwrap_or_default()
            }
            Err(error) => {
                set_error(format!("clipboard_read_text failed: {error:?}"));
                String::new()
            }
        }
    }

    /// Install a single persistent ResizeObserver on `canvas_id`. Does not
    /// allocate JS closures per frame; poll with `resize_take_changed`.
    pub fn resize_observe(canvas_id: &str) -> bool {
        let Some(doc) = window().and_then(|w| w.document()) else {
            set_error("no browser document available");
            return false;
        };
        let Some(el) = doc.get_element_by_id(canvas_id) else {
            set_error(format!("canvas element '{}' not found", canvas_id));
            return false;
        };
        let callback = Closure::wrap(Box::new(|entries: js_sys::Array| {
            if let Some(raw) = entries.iter().next()
                && let Ok(entry) = raw.dyn_into::<web_sys::ResizeObserverEntry>()
                && let Some(first_box) = entry.content_box_size().iter().next()
                && let Ok(size) = first_box.dyn_into::<web_sys::ResizeObserverSize>()
            {
                RESIZE_LAST_W.with(|w| w.set(size.inline_size()));
                RESIZE_LAST_H.with(|h| h.set(size.block_size()));
                RESIZE_DIRTY.with(|d| d.set(true));
            }
        }) as Box<dyn FnMut(js_sys::Array)>);
        let observer = match web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()) {
            Ok(obs) => obs,
            Err(error) => {
                set_error(format!("ResizeObserver::new failed: {error:?}"));
                return false;
            }
        };
        observer.observe(&el);
        RESIZE_OBSERVER.with(|slot| {
            if let Some((prev, _)) = slot.borrow_mut().take() {
                prev.disconnect();
            }
            *slot.borrow_mut() = Some((observer, callback));
        });
        clear_error();
        true
    }

    pub fn resize_take_changed() -> bool {
        RESIZE_DIRTY.with(|d| {
            let changed = d.get();
            d.set(false);
            changed
        })
    }

    pub fn resize_last_width() -> f64 {
        RESIZE_LAST_W.with(std::cell::Cell::get)
    }

    pub fn resize_last_height() -> f64 {
        RESIZE_LAST_H.with(std::cell::Cell::get)
    }

    pub fn resize_unobserve() -> bool {
        let removed = RESIZE_OBSERVER.with(|slot| slot.borrow_mut().take());
        if let Some((obs, _)) = removed {
            obs.disconnect();
            clear_error();
            true
        } else {
            false
        }
    }

    pub fn request_fullscreen(canvas_id: &str) -> bool {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            set_error("no browser document available".to_owned());
            return false;
        };
        let Some(el) = doc.get_element_by_id(canvas_id) else {
            set_error(format!("canvas element '{}' not found", canvas_id));
            return false;
        };
        match el.request_fullscreen() {
            Ok(_) => {
                clear_error();
                true
            }
            Err(error) => {
                set_error(format!("request_fullscreen failed: {error:?}"));
                false
            }
        }
    }

    pub fn exit_fullscreen() -> bool {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            set_error("no browser document available".to_owned());
            return false;
        };
        doc.exit_fullscreen();
        clear_error();
        true
    }

    pub fn request_pointer_lock(canvas_id: &str) -> bool {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            set_error("no browser document available".to_owned());
            return false;
        };
        let Some(el) = doc.get_element_by_id(canvas_id) else {
            set_error(format!("canvas element '{}' not found", canvas_id));
            return false;
        };
        el.request_pointer_lock();
        clear_error();
        true
    }

    pub fn exit_pointer_lock() -> bool {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            set_error("no browser document available".to_owned());
            return false;
        };
        doc.exit_pointer_lock();
        clear_error();
        true
    }

    fn gamepad(index: u32) -> Option<web_sys::Gamepad> {
        let pads = window()?.navigator().get_gamepads().ok()?;
        pads.get(index).dyn_into::<web_sys::Gamepad>().ok()
    }

    pub fn gamepad_count() -> u32 {
        let Some(window) = window() else { return 0 };
        let Ok(pads) = window.navigator().get_gamepads() else {
            return 0;
        };
        (0..pads.length())
            .filter_map(|index| pads.get(index).dyn_into::<web_sys::Gamepad>().ok())
            .filter(|pad| pad.connected())
            .count() as u32
    }

    pub fn gamepad_connected(index: u32) -> bool {
        gamepad(index).map(|pad| pad.connected()).unwrap_or(false)
    }

    pub fn gamepad_axis(index: u32, axis: u32) -> f64 {
        let Some(pad) = gamepad(index) else {
            return 0.0;
        };
        pad.axes().get(axis).as_f64().unwrap_or(0.0)
    }

    pub fn gamepad_button(index: u32, button: u32) -> bool {
        let Some(pad) = gamepad(index) else {
            return false;
        };
        pad.buttons()
            .get(button)
            .dyn_into::<web_sys::GamepadButton>()
            .map(|button| button.pressed())
            .unwrap_or(false)
    }

    pub fn device_pixel_ratio() -> f64 {
        window()
            .map(|window| window.device_pixel_ratio())
            .unwrap_or(1.0)
            .max(1.0)
    }

    pub fn performance_mark(name: &str) -> bool {
        let Some(performance) = performance() else {
            set_error("browser performance object is unavailable");
            return false;
        };
        match performance.mark(name) {
            Ok(()) => {
                clear_error();
                true
            }
            Err(error) => {
                set_error(format!("performance.mark failed: {error:?}"));
                false
            }
        }
    }

    pub fn performance_measure(name: &str, start_mark: &str, end_mark: &str) -> bool {
        let Some(performance) = performance() else {
            set_error("browser performance object is unavailable");
            return false;
        };
        match performance.measure_with_start_mark_and_end_mark(name, start_mark, end_mark) {
            Ok(()) => {
                clear_error();
                true
            }
            Err(error) => {
                set_error(format!("performance.measure failed: {error:?}"));
                false
            }
        }
    }

    pub fn frame_stats_json() -> String {
        FRAME_STATS.with(|stats| {
            let stats = stats.borrow();
            let average_cpu = if stats.frames == 0 {
                0.0
            } else {
                stats.total_cpu_ms / stats.frames as f64
            };
            let first_memory = stats.first_memory_bytes.unwrap_or(stats.last_memory_bytes);
            let memory_delta = stats.last_memory_bytes.saturating_sub(first_memory);
            format!(
                "{{\"frames\":{},\"lastCpuMs\":{:.3},\"avgCpuMs\":{:.3},\"worstCpuMs\":{:.3},\"lastIntervalMs\":{:.3},\"worstIntervalMs\":{:.3},\"wasmMemoryBytes\":{},\"wasmMemoryDeltaBytes\":{},\"wasmMemoryPeakBytes\":{}}}",
                stats.frames,
                stats.last_cpu_ms,
                average_cpu,
                stats.worst_cpu_ms,
                stats.last_interval_ms,
                stats.worst_interval_ms,
                stats.last_memory_bytes,
                memory_delta,
                stats.peak_memory_bytes,
            )
        })
    }

    pub fn memory_stats_json() -> String {
        let bytes = wasm_memory_bytes().unwrap_or(0);
        format!(
            "{{\"wasmMemoryBytes\":{},\"wasmMemoryPages\":{}}}",
            bytes,
            bytes / 65536
        )
    }

    pub fn frame_stats_reset() {
        FRAME_STATS.with(|stats| *stats.borrow_mut() = FrameStats::default());
    }
}

#[cfg(target_arch = "wasm32")]
pub fn input_install() -> bool {
    browser::install_input()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn input_install() -> bool {
    set_error("input_install is only available on wasm32 browser targets");
    false
}

#[cfg(target_arch = "wasm32")]
pub fn key_down(code: &str) -> bool {
    browser::key_down(code)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn key_down(_code: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn key_pressed(code: &str) -> bool {
    browser::key_pressed(code)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn key_pressed(_code: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn mouse_x() -> f64 {
    browser::mouse_x()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn mouse_x() -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn mouse_y() -> f64 {
    browser::mouse_y()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn mouse_y() -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn mouse_down(button: u32) -> bool {
    browser::mouse_down(button)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn mouse_down(_button: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn input_end_frame() {
    browser::input_end_frame();
}

#[cfg(not(target_arch = "wasm32"))]
pub fn input_end_frame() {}

#[cfg(target_arch = "wasm32")]
pub fn raf_start<F: FnMut(f64) + 'static>(callback: F) -> bool {
    browser::raf_start(callback)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn raf_start<F: FnMut(f64) + 'static>(_callback: F) -> bool {
    set_error("raf_start is only available on wasm32 browser targets");
    false
}

#[cfg(target_arch = "wasm32")]
pub fn canvas_metrics_fill(canvas_id: &str, out: &mut [f64; 7]) -> bool {
    browser::canvas_metrics_fill(canvas_id, out)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn canvas_metrics_fill(_canvas_id: &str, out: &mut [f64; 7]) -> bool {
    out.fill(0.0);
    false
}

#[cfg(target_arch = "wasm32")]
pub fn canvas_width(canvas_id: &str) -> u32 {
    browser::canvas_size(canvas_id).map(|(w, _)| w).unwrap_or(0)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn canvas_width(_canvas_id: &str) -> u32 {
    0
}

#[cfg(target_arch = "wasm32")]
pub fn canvas_height(canvas_id: &str) -> u32 {
    browser::canvas_size(canvas_id).map(|(_, h)| h).unwrap_or(0)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn canvas_height(_canvas_id: &str) -> u32 {
    0
}

#[cfg(target_arch = "wasm32")]
pub fn set_status(text: &str) -> bool {
    browser::set_status(text)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn set_status(_text: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn set_title(text: &str) -> bool {
    browser::set_title(text)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn set_title(_text: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn audio_beep(frequency: f32, duration_ms: u32, volume: f32) -> bool {
    browser::audio_beep(frequency, duration_ms, volume)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn audio_beep(_frequency: f32, _duration_ms: u32, _volume: f32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn pointer_count() -> u32 {
    browser::pointer_count()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pointer_count() -> u32 {
    0
}

#[cfg(target_arch = "wasm32")]
pub fn pointer_x(index: u32) -> f64 {
    browser::pointer_x(index)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pointer_x(_index: u32) -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn pointer_y(index: u32) -> f64 {
    browser::pointer_y(index)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pointer_y(_index: u32) -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn pointer_down(index: u32) -> bool {
    browser::pointer_down(index)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pointer_down(_index: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn pointer_pressure(index: u32) -> f32 {
    browser::pointer_pressure(index)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pointer_pressure(_index: u32) -> f32 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn pointer_is_touch(index: u32) -> bool {
    browser::pointer_is_touch(index)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pointer_is_touch(_index: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn pointer_is_primary(index: u32) -> bool {
    browser::pointer_is_primary(index)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pointer_is_primary(_index: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub async fn fetch_bytes(url: String) -> Vec<u8> {
    browser::fetch_bytes(url).await
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn fetch_bytes(_url: String) -> Vec<u8> {
    set_error("fetch_bytes is only available on wasm32 browser targets");
    Vec::new()
}

#[cfg(target_arch = "wasm32")]
pub async fn audio_decode(data: Vec<u8>) -> u32 {
    browser::audio_decode(data).await
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn audio_decode(_data: Vec<u8>) -> u32 {
    set_error("audio_decode is only available on wasm32 browser targets");
    0
}

#[cfg(target_arch = "wasm32")]
pub fn audio_play(buffer_handle: u32, volume: f32, looping: bool) -> u32 {
    browser::audio_play(buffer_handle, volume, looping)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn audio_play(_buffer_handle: u32, _volume: f32, _looping: bool) -> u32 {
    0
}

#[cfg(target_arch = "wasm32")]
pub fn audio_destroy_buffer(buffer_handle: u32) -> bool {
    browser::audio_destroy_buffer(buffer_handle)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn audio_destroy_buffer(_buffer_handle: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn audio_stop(voice_handle: u32) -> bool {
    browser::audio_stop(voice_handle)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn audio_stop(_voice_handle: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn gamepad_count() -> u32 {
    browser::gamepad_count()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn gamepad_count() -> u32 {
    0
}

#[cfg(target_arch = "wasm32")]
pub fn gamepad_connected(index: u32) -> bool {
    browser::gamepad_connected(index)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn gamepad_connected(_index: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn gamepad_axis(index: u32, axis: u32) -> f64 {
    browser::gamepad_axis(index, axis)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn gamepad_axis(_index: u32, _axis: u32) -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn gamepad_button(index: u32, button: u32) -> bool {
    browser::gamepad_button(index, button)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn gamepad_button(_index: u32, _button: u32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn device_pixel_ratio() -> f64 {
    browser::device_pixel_ratio()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn device_pixel_ratio() -> f64 {
    1.0
}

#[cfg(target_arch = "wasm32")]
pub fn performance_mark(name: &str) -> bool {
    browser::performance_mark(name)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn performance_mark(_name: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn performance_measure(name: &str, start_mark: &str, end_mark: &str) -> bool {
    browser::performance_measure(name, start_mark, end_mark)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn performance_measure(_name: &str, _start_mark: &str, _end_mark: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn frame_stats_json() -> String {
    browser::frame_stats_json()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn frame_stats_json() -> String {
    "{\"frames\":0,\"lastCpuMs\":0.0,\"avgCpuMs\":0.0,\"worstCpuMs\":0.0,\"lastIntervalMs\":0.0,\"worstIntervalMs\":0.0,\"wasmMemoryBytes\":0,\"wasmMemoryDeltaBytes\":0,\"wasmMemoryPeakBytes\":0}".to_owned()
}

#[cfg(target_arch = "wasm32")]
pub fn memory_stats_json() -> String {
    browser::memory_stats_json()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn memory_stats_json() -> String {
    r#"{"wasmMemoryBytes":0,"wasmMemoryPages":0}"#.to_owned()
}

#[cfg(target_arch = "wasm32")]
pub fn frame_stats_reset() {
    browser::frame_stats_reset();
}

#[cfg(not(target_arch = "wasm32"))]
pub fn frame_stats_reset() {}

#[cfg(target_arch = "wasm32")]
pub fn canvas_origin_x(canvas_id: &str) -> f64 {
    browser::canvas_origin_x(canvas_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn canvas_origin_x(_canvas_id: &str) -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn canvas_origin_y(canvas_id: &str) -> f64 {
    browser::canvas_origin_y(canvas_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn canvas_origin_y(_canvas_id: &str) -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn canvas_css_width(canvas_id: &str) -> f64 {
    browser::canvas_css_width(canvas_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn canvas_css_width(_canvas_id: &str) -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn canvas_css_height(canvas_id: &str) -> f64 {
    browser::canvas_css_height(canvas_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn canvas_css_height(_canvas_id: &str) -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn audio_set_voice_gain(voice_handle: u32, volume: f32) -> bool {
    browser::audio_set_voice_gain(voice_handle, volume)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn audio_set_voice_gain(_voice_handle: u32, _volume: f32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn request_fullscreen(canvas_id: &str) -> bool {
    browser::request_fullscreen(canvas_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn request_fullscreen(_canvas_id: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn exit_fullscreen() -> bool {
    browser::exit_fullscreen()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn exit_fullscreen() -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn request_pointer_lock(canvas_id: &str) -> bool {
    browser::request_pointer_lock(canvas_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn request_pointer_lock(_canvas_id: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn exit_pointer_lock() -> bool {
    browser::exit_pointer_lock()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn exit_pointer_lock() -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn audio_set_voice_pan(voice_handle: u32, pan: f32) -> bool {
    browser::audio_set_voice_pan(voice_handle, pan)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn audio_set_voice_pan(_voice_handle: u32, _pan: f32) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub async fn clipboard_write_text(text: String) -> bool {
    browser::clipboard_write_text(text).await
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn clipboard_write_text(_text: String) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub async fn clipboard_read_text() -> String {
    browser::clipboard_read_text().await
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn clipboard_read_text() -> String {
    String::new()
}

#[cfg(target_arch = "wasm32")]
pub fn resize_observe(canvas_id: &str) -> bool {
    browser::resize_observe(canvas_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resize_observe(_canvas_id: &str) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn resize_take_changed() -> bool {
    browser::resize_take_changed()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resize_take_changed() -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn resize_last_width() -> f64 {
    browser::resize_last_width()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resize_last_width() -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn resize_last_height() -> f64 {
    browser::resize_last_height()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resize_last_height() -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn resize_unobserve() -> bool {
    browser::resize_unobserve()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resize_unobserve() -> bool {
    false
}
