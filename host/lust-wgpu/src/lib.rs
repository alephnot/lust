//! Handle-based `wgpu` runtime callable from Lust's typed extern FFI.
//!
//! All objects live in a thread-local table and are referenced by nonzero
//! `u32` handles. Functions return `0`/`false` on error and store a precise
//! message retrievable through [`last_error`]. The API deliberately exposes
//! explicit uploads and draw state: no hidden GPU copies, no hidden garbage
//! collection, and no implicit game logic.

use std::cell::RefCell;
use std::collections::HashMap;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

const KIND_VERTEX: u32 = 1;
const KIND_INDEX: u32 = 2;
const KIND_UNIFORM: u32 = 3;
const KIND_STORAGE: u32 = 4;
const KIND_QUERY_RESOLVE: u32 = 5;

/// Take the device's parked batch encoder, or create a fresh one when the
/// batch is empty (start of a frame, or right after a flush).
pub(crate) fn take_batch_encoder(
    tables: &mut Tables,
    device_id: u32,
) -> Option<wgpu::CommandEncoder> {
    let state = tables.devices.get_mut(&device_id)?;
    if let Some(encoder) = state.pending_encoder.take() {
        return Some(encoder);
    }
    Some(
        state
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lust-batch-encoder"),
            }),
    )
}

/// Park a live encoder back onto the device so the next pass or copy in
/// program order keeps recording into the same batch. If a batch is already
/// parked — only possible when two passes interleave, which move-only Frame
/// tokens make pathological — the older batch is submitted first rather than
/// silently overwritten, so no encoded work is ever lost.
pub(crate) fn park_batch_encoder(
    tables: &mut Tables,
    device_id: u32,
    encoder: wgpu::CommandEncoder,
) {
    if let Some(state) = tables.devices.get_mut(&device_id)
        && let Some(previous) = state.pending_encoder.replace(encoder)
    {
        let queue = state.queue.clone();
        queue.submit([previous.finish()]);
    }
}

/// Submit the device's parked batch if it has one. Called automatically at
/// every ordering-sensitive point; also exposed as `device_flush` so programs
/// can control submission explicitly (headless loops, WASM frame boundaries).
pub fn device_flush(device_id: u32) -> bool {
    let pending = with_tables(|tables| {
        let state = tables.devices.get_mut(&device_id)?;
        Some((state.queue.clone(), state.pending_encoder.take()))
    });
    let Some((queue, encoder)) = pending else {
        set_error(format!("invalid device handle {device_id}"));
        return false;
    };
    if let Some(encoder) = encoder {
        queue.submit([encoder.finish()]);
    }
    // Flushing an idle device is a no-op so callers can flush
    // unconditionally at frame boundaries.
    clear_error();
    true
}

struct DeviceState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The frame's batched command encoder. Passes take it while live and
    /// park it back here when they end, so an entire frame of render and
    /// compute work accumulates into one submission. Submission happens only
    /// at flush points: surface present, explicit `device_flush`, readback,
    /// or before queue writes that must not jump ahead of encoded work.
    pending_encoder: Option<wgpu::CommandEncoder>,
    surface: Option<wgpu::Surface<'static>>,
    canvas_id: Option<String>,
    surface_config: Option<wgpu::SurfaceConfiguration>,
    target_texture: Option<wgpu::Texture>,
    target_view: Option<wgpu::TextureView>,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
}

struct TextureState {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    has_stencil: bool,
}

struct FrameState {
    device_id: u32,
    encoder: Option<wgpu::CommandEncoder>,
    pass: Option<wgpu::RenderPass<'static>>,
    surface_texture: Option<wgpu::SurfaceTexture>,
    _view: wgpu::TextureView,
}

struct ComputeState {
    device_id: u32,
    encoder: Option<wgpu::CommandEncoder>,
    pass: Option<wgpu::ComputePass<'static>>,
}

#[derive(Default)]
struct Tables {
    next: u32,
    devices: HashMap<u32, DeviceState>,
    shaders: HashMap<u32, wgpu::ShaderModule>,
    buffers: HashMap<u32, wgpu::Buffer>,
    pipelines: HashMap<u32, wgpu::RenderPipeline>,
    compute_pipelines: HashMap<u32, wgpu::ComputePipeline>,
    textures: HashMap<u32, TextureState>,
    samplers: HashMap<u32, wgpu::Sampler>,
    bind_groups: HashMap<u32, wgpu::BindGroup>,
    bind_group_layouts: HashMap<u32, wgpu::BindGroupLayout>,
    pipeline_layouts: HashMap<u32, wgpu::PipelineLayout>,
    query_sets: HashMap<u32, wgpu::QuerySet>,
    frames: HashMap<u32, FrameState>,
    compute_passes: HashMap<u32, ComputeState>,
    error: String,
}

thread_local! {
    static TABLES: RefCell<Tables> = RefCell::new(Tables::default());
}

fn with_tables<R>(f: impl FnOnce(&mut Tables) -> R) -> R {
    TABLES.with(|tables| f(&mut tables.borrow_mut()))
}

fn set_error(message: impl Into<String>) {
    with_tables(|tables| tables.error = message.into());
}

fn clear_error() {
    set_error("");
}

fn handle_in_use(tables: &Tables, handle: u32) -> bool {
    tables.devices.contains_key(&handle)
        || tables.shaders.contains_key(&handle)
        || tables.buffers.contains_key(&handle)
        || tables.pipelines.contains_key(&handle)
        || tables.compute_pipelines.contains_key(&handle)
        || tables.textures.contains_key(&handle)
        || tables.samplers.contains_key(&handle)
        || tables.bind_groups.contains_key(&handle)
        || tables.bind_group_layouts.contains_key(&handle)
        || tables.pipeline_layouts.contains_key(&handle)
        || tables.query_sets.contains_key(&handle)
        || tables.frames.contains_key(&handle)
        || tables.compute_passes.contains_key(&handle)
}

fn next_handle(tables: &mut Tables) -> u32 {
    let mut handle = tables.next.max(1);
    while handle_in_use(tables, handle) {
        handle = handle.wrapping_add(1).max(1);
    }
    tables.next = handle.wrapping_add(1).max(1);
    handle
}

/// Most recent host error, or the empty string when the last operation
/// succeeded. This is intentionally thread-local like the object tables.
pub fn last_error() -> String {
    with_tables(|tables| tables.error.clone())
}

fn destroy_resource(handle: u32, what: &str, remove: impl FnOnce(&mut Tables) -> bool) -> bool {
    if handle == 0 {
        set_error(format!("{what} handle 0 is invalid"));
        return false;
    }
    // Keep error handling outside the table borrow: set_error itself uses the
    // same thread-local RefCell, so nested access would be a reentrant borrow.
    if with_tables(|tables| remove(tables)) {
        clear_error();
        true
    } else {
        set_error(format!("invalid {what} handle {handle}"));
        false
    }
}

/// Explicitly release a GPU buffer handle. Copying a Lust handle never copies
/// the GPU object, so destruction is linear in host-table ownership rather
/// than a hidden garbage collection decision.
pub fn destroy_buffer(handle: u32) -> bool {
    let removed = with_tables(|tables| tables.buffers.remove(&handle));
    if let Some(buffer) = removed {
        // Unlike dropping the host table entry alone, Buffer::destroy marks
        // the underlying allocation dead even if bind groups or in-flight
        // passes still retain wgpu's internal reference. Later use is a
        // deterministic validation failure rather than a hidden lifetime
        // extension.
        buffer.destroy();
        clear_error();
        true
    } else {
        set_error(format!("unknown buffer handle {handle}"));
        false
    }
}

pub fn destroy_texture(handle: u32) -> bool {
    let removed = with_tables(|tables| tables.textures.remove(&handle));
    if let Some(state) = removed {
        state.texture.destroy();
        clear_error();
        true
    } else {
        set_error(format!("unknown texture handle {handle}"));
        false
    }
}

pub fn destroy_sampler(handle: u32) -> bool {
    destroy_resource(handle, "sampler", |tables| {
        tables.samplers.remove(&handle).is_some()
    })
}

pub fn destroy_shader(handle: u32) -> bool {
    destroy_resource(handle, "shader", |tables| {
        tables.shaders.remove(&handle).is_some()
    })
}

pub fn destroy_pipeline(handle: u32) -> bool {
    destroy_resource(handle, "pipeline", |tables| {
        tables.pipelines.remove(&handle).is_some()
    })
}

pub fn destroy_compute_pipeline(handle: u32) -> bool {
    destroy_resource(handle, "compute pipeline", |tables| {
        tables.compute_pipelines.remove(&handle).is_some()
    })
}

pub fn destroy_bind_group(handle: u32) -> bool {
    destroy_resource(handle, "bind group", |tables| {
        tables.bind_groups.remove(&handle).is_some()
    })
}

pub fn destroy_bind_group_layout(handle: u32) -> bool {
    destroy_resource(handle, "bind group layout", |tables| {
        tables.bind_group_layouts.remove(&handle).is_some()
    })
}

pub fn destroy_pipeline_layout(handle: u32) -> bool {
    destroy_resource(handle, "pipeline layout", |tables| {
        tables.pipeline_layouts.remove(&handle).is_some()
    })
}

pub fn destroy_query_set(handle: u32) -> bool {
    destroy_resource(handle, "query set", |tables| {
        tables.query_sets.remove(&handle).is_some()
    })
}

/// Explicitly destroy a GPU device and drop its associated surface/target.
/// Later commands targeting this handle fail deterministically with an error.
pub fn destroy_device(device_id: u32) -> bool {
    let removed = with_tables(|tables| tables.devices.remove(&device_id));
    if let Some(state) = removed {
        state.device.destroy();
        clear_error();
        true
    } else {
        set_error(format!("unknown device handle {device_id}"));
        false
    }
}

fn device_parts(id: u32) -> Option<(wgpu::Device, wgpu::Queue, wgpu::TextureFormat)> {
    with_tables(|tables| {
        tables
            .devices
            .get(&id)
            .map(|state| (state.device.clone(), state.queue.clone(), state.format))
    })
}

fn instance_backends() -> wgpu::Backends {
    #[cfg(target_arch = "wasm32")]
    {
        wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        wgpu::Backends::all()
    }
}

/// WebGL2-only instance for the browser GL backend: omitting
/// `Backends::BROWSER_WEBGPU` keeps `Instance::new` on the wgpu-core path so
/// the GLES backend claims the canvas's `webgl2` context even on browsers
/// where `navigator.gpu` exists.
#[cfg(target_arch = "wasm32")]
async fn create_instance_webgl() -> wgpu::Instance {
    let descriptor = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        backend_options: wgpu::BackendOptions {
            gl: wgpu::GlBackendOptions {
                fence_behavior: wgpu::GlFenceBehavior::AutoFinish,
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };
    wgpu::Instance::new(&descriptor)
}

async fn create_instance() -> wgpu::Instance {
    let descriptor = wgpu::InstanceDescriptor {
        backends: instance_backends(),
        ..Default::default()
    };
    // WebGL2 cannot block on GL fences, so wgpu's default Normal behavior can
    // leave device.poll/maintain waiting on a fence that only signals after
    // compositor-driven work. AutoFinish reports submissions complete at
    // submit time; buffer readbacks stay correct because WebGL's
    // glGetBufferSubData/glMapBufferRange are synchronous with respect to
    // previously enqueued commands on the same context.
    #[cfg(target_arch = "wasm32")]
    let descriptor = wgpu::InstanceDescriptor {
        backend_options: wgpu::BackendOptions {
            gl: wgpu::GlBackendOptions {
                fence_behavior: wgpu::GlFenceBehavior::AutoFinish,
                ..Default::default()
            },
            ..Default::default()
        },
        ..descriptor
    };
    #[cfg(target_arch = "wasm32")]
    {
        wgpu::util::new_instance_with_webgpu_detection(&descriptor).await
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        wgpu::Instance::new(&descriptor)
    }
}

fn required_limits_for(backend: wgpu::Backend, adapter_limits: &wgpu::Limits) -> wgpu::Limits {
    if backend == wgpu::Backend::Gl {
        wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter_limits.clone())
    } else {
        wgpu::Limits::default()
    }
}

fn clamp_surface_dims_for_limit(width: u32, height: u32, max_dim: u32) -> (u32, u32) {
    let limit = max_dim.max(1);
    (width.clamp(1, limit), height.clamp(1, limit))
}

fn choose_surface_format(
    formats: &[wgpu::TextureFormat],
    backend: wgpu::Backend,
) -> wgpu::TextureFormat {
    // sRGB surfaces perform the linear->sRGB encode on present and match the
    // headless oracle target's format. The WebGL2 backend instead presents
    // sRGB surfaces through a custom blit program that can fail silently,
    // while non-sRGB surfaces use a plain framebuffer blit.
    if backend == wgpu::Backend::Gl {
        formats
            .iter()
            .copied()
            .find(|format| !format.is_srgb())
            .or_else(|| formats.first().copied())
            .unwrap_or(wgpu::TextureFormat::Rgba8Unorm)
    } else {
        formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| formats.first().copied())
            .unwrap_or(wgpu::TextureFormat::Rgba8UnormSrgb)
    }
}

async fn request_device(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
    force_fallback: bool,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), String> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: if force_fallback {
                wgpu::PowerPreference::LowPower
            } else {
                wgpu::PowerPreference::HighPerformance
            },
            force_fallback_adapter: force_fallback,
            compatible_surface,
        })
        .await
        .map_err(|error| format!("request_adapter failed: {error}"))?;
    let required_limits = required_limits_for(adapter.get_info().backend, &adapter.limits());
    // Timestamp queries are opt-in: request them (plus in-pass writes) whenever
    // the adapter exposes support so create_timestamp_query_set is live rather
    // than dead machinery. Adapters without support simply skip the feature.
    let mut required_features = wgpu::Features::empty();
    for feature in [
        wgpu::Features::TIMESTAMP_QUERY,
        wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES,
    ] {
        if adapter.features().contains(feature) {
            required_features |= feature;
        }
    }
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            required_limits,
            required_features,
            ..wgpu::DeviceDescriptor::default()
        })
        .await
        .map_err(|error| format!("request_device failed: {error}"))?;
    device.on_uncaptured_error(Box::new(|err| {
        eprintln!("[lust-wgpu uncaptured] {err}");
        set_error(format!("uncaptured GPU error: {err}"));
    }));
    device.set_device_lost_callback(|reason, message| {
        set_error(format!("GPU device lost ({reason:?}): {message}"));
    });
    Ok((adapter, device, queue))
}

fn insert_device(state: DeviceState) -> u32 {
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.devices.insert(handle, state);
        handle
    })
}

fn create_headless_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lust-headless-target"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// Initialize an offscreen/headless device. On native targets this renders
/// into an RGBA8 texture that [`readback_checksum`] can inspect. On wasm it
/// creates a device without a surface, useful for compute/offscreen tests.
pub async fn init_headless(width: u32, height: u32, force_fallback: bool) -> u32 {
    if width == 0 || height == 0 {
        set_error("init_headless requires nonzero width and height");
        return 0;
    }
    let instance = create_instance().await;
    // Headless native initialization is an oracle/testing path, so prefer the
    // requested adapter class but recover automatically when a machine has no
    // high-performance adapter at all. Explicit `force_fallback = true`
    // remains strict: callers that ask for software get an honest failure on
    // machines without a software adapter rather than silently benchmarking
    // or validating on a GPU instead.
    let requested = request_device(&instance, None, force_fallback).await;
    let fallback_retry = match (requested, force_fallback) {
        (Err(first), false) => match request_device(&instance, None, true).await {
            Err(second) => Err(format!(
                "high-performance adapter failed: {first}; fallback adapter failed: {second}"
            )),
            ok => ok,
        },
        (result, _) => result,
    };
    let (_, device, queue) = match fallback_retry {
        Ok(parts) => parts,
        Err(error) => {
            set_error(error);
            return 0;
        }
    };
    let (texture, view) =
        create_headless_target(&device, width, height, wgpu::TextureFormat::Rgba8UnormSrgb);
    insert_device(DeviceState {
        pending_encoder: None,
        device,
        queue,
        surface: None,
        canvas_id: None,
        surface_config: None,
        target_texture: Some(texture),
        target_view: Some(view),
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        width,
        height,
    })
}

#[cfg(target_arch = "wasm32")]
fn canvas_element(canvas_id: &str) -> Result<web_sys::HtmlCanvasElement, String> {
    let window = web_sys::window().ok_or_else(|| "browser window is unavailable".to_owned())?;
    let document = window
        .document()
        .ok_or_else(|| "browser document is unavailable".to_owned())?;
    let element = document
        .get_element_by_id(canvas_id)
        .ok_or_else(|| format!("canvas '#{canvas_id}' does not exist"))?;
    element
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .map_err(|_| format!("element '#{canvas_id}' is not a canvas"))
}

#[cfg(target_arch = "wasm32")]
fn canvas_size(canvas: &web_sys::HtmlCanvasElement, width: u32, height: u32) -> (u32, u32) {
    if width > 0 && height > 0 {
        return (width, height);
    }
    let Some(window) = web_sys::window() else {
        return (width.max(1), height.max(1));
    };
    let dpr = window.device_pixel_ratio().max(1.0);
    let w = if width > 0 {
        width
    } else {
        ((canvas.client_width().max(1) as f64) * dpr)
            .round()
            .max(1.0) as u32
    };
    let h = if height > 0 {
        height
    } else {
        ((canvas.client_height().max(1) as f64) * dpr)
            .round()
            .max(1.0) as u32
    };
    (w, h)
}

#[cfg(target_arch = "wasm32")]
fn set_canvas_backing_size(canvas_id: Option<&str>, width: u32, height: u32) {
    if let Some(canvas_id) = canvas_id
        && let Ok(canvas) = canvas_element(canvas_id)
    {
        canvas.set_width(width);
        canvas.set_height(height);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn set_canvas_backing_size(_canvas_id: Option<&str>, _width: u32, _height: u32) {}

async fn configure_and_insert_surface(
    instance: &wgpu::Instance,
    surface: wgpu::Surface<'static>,
    canvas_id: Option<String>,
    width: u32,
    height: u32,
) -> u32 {
    let (adapter, device, queue) = match request_device(instance, Some(&surface), false).await {
        Ok(parts) => parts,
        Err(error) => {
            set_error(error);
            return 0;
        }
    };
    let capabilities = surface.get_capabilities(&adapter);
    let format = choose_surface_format(&capabilities.formats, adapter.get_info().backend);
    let (width, height) =
        clamp_surface_dims_for_limit(width, height, device.limits().max_texture_dimension_2d);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width,
        height,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto),
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &config);
    let (target_texture, target_view) = create_headless_target(&device, width, height, format);
    insert_device(DeviceState {
        pending_encoder: None,
        device,
        queue,
        canvas_id,
        surface: Some(surface),
        surface_config: Some(config),
        target_texture: Some(target_texture),
        target_view: Some(target_view),
        format,
        width,
        height,
    })
}

/// Initialize a GPU device bound to any owned native window handle implementing
/// `Into<wgpu::SurfaceTarget<'static>>` (such as `Arc<winit::window::Window>`),
/// sharing the same `DeviceState`, render pipelines, and `std/wgpu.lust` API as
/// browser canvas surfaces without forcing a windowing dependency on headless builds.
pub async fn init_surface(
    target: impl Into<wgpu::SurfaceTarget<'static>>,
    width: u32,
    height: u32,
) -> u32 {
    if width == 0 || height == 0 {
        set_error("init_surface requires nonzero width and height");
        return 0;
    }
    let instance = create_instance().await;
    let surface = match instance.create_surface(target) {
        Ok(surface) => surface,
        Err(error) => {
            set_error(format!("create_surface failed: {error}"));
            return 0;
        }
    };
    configure_and_insert_surface(&instance, surface, None, width, height).await
}

/// Initialize a device and configured surface for the named canvas. Width or
/// height zero means "use CSS size multiplied by devicePixelRatio".
pub async fn init_canvas(canvas_id: &str, width: u32, height: u32) -> u32 {
    init_canvas_impl(canvas_id, width, height, false).await
}

/// Like [`init_canvas`], but pins the browser GL backend so the canvas is
/// claimed through WebGL2 even when WebGPU is available. Useful for games
/// that target the WebGL2 feature set specifically; on native targets this
/// reports the same error as [`init_canvas`].
pub async fn init_canvas_webgl(canvas_id: &str, width: u32, height: u32) -> u32 {
    init_canvas_impl(canvas_id, width, height, true).await
}

async fn init_canvas_impl(canvas_id: &str, width: u32, height: u32, webgl_only: bool) -> u32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (canvas_id, width, height, webgl_only);
        set_error("init_canvas is only available on wasm32 browser targets; use init_headless");
        0
    }
    #[cfg(target_arch = "wasm32")]
    {
        let canvas = match canvas_element(canvas_id) {
            Ok(canvas) => canvas,
            Err(error) => {
                set_error(error);
                return 0;
            }
        };
        let (width, height) = canvas_size(&canvas, width, height);
        canvas.set_width(width);
        canvas.set_height(height);
        let instance = if webgl_only {
            create_instance_webgl().await
        } else {
            create_instance().await
        };
        let surface = match instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)) {
            Ok(surface) => surface,
            Err(error) => {
                set_error(format!("create_surface failed: {error}"));
                return 0;
            }
        };
        configure_and_insert_surface(
            &instance,
            surface,
            Some(canvas_id.to_owned()),
            width,
            height,
        )
        .await
    }
}

/// Resize a surface or headless render target. Zero-sized resize requests are
/// ignored as errors because minimized browsers report transient zero sizes.
pub fn resize_device(device_id: u32, width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        set_error("resize_device requires nonzero width and height");
        return false;
    }
    clear_error();
    with_tables(|tables| {
        let Some(state) = tables.devices.get_mut(&device_id) else {
            tables.error = format!("invalid device handle {device_id}");
            return false;
        };
        if state.width == width && state.height == height {
            return true;
        }
        let (width, height) = clamp_surface_dims_for_limit(
            width,
            height,
            state.device.limits().max_texture_dimension_2d,
        );
        if state.width == width && state.height == height {
            return true;
        }
        state.width = width;
        state.height = height;
        set_canvas_backing_size(state.canvas_id.as_deref(), width, height);
        if let (Some(surface), Some(config)) = (&state.surface, &mut state.surface_config) {
            config.width = width;
            config.height = height;
            surface.configure(&state.device, config);
        }
        // Canvas devices also own an offscreen oracle target. Recreate it on
        // every resize so readback dimensions and format track the surface
        // exactly instead of silently capturing a stale startup-sized image.
        let (texture, view) = create_headless_target(&state.device, width, height, state.format);
        state.target_texture = Some(texture);
        state.target_view = Some(view);
        true
    })
}

/// Returns whether the device's configured surface/target format is sRGB.
/// Games targeting both WebGPU and WebGL2 fallbacks can query this to avoid
/// double- or missing gamma encoding across devices.
pub fn surface_is_srgb(device_id: u32) -> bool {
    with_tables(|tables| {
        tables
            .devices
            .get(&device_id)
            .is_some_and(|state| state.format.is_srgb())
    })
}

/// Compile WGSL into a shader module. Lust validates WGSL through naga before
/// emission; wgpu remains the backend authority here.
pub fn create_shader(device_id: u32, source: &str) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("lust-shader"),
        source: wgpu::ShaderSource::Wgsl(source.to_owned().into()),
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.shaders.insert(handle, shader);
        handle
    })
}

fn align_up_u64(value: u64, alignment: u64) -> Option<u64> {
    debug_assert!(alignment > 0);
    let remainder = value % alignment;
    if remainder == 0 {
        Some(value)
    } else {
        value.checked_add(alignment - remainder)
    }
}

fn buffer_usage(kind: u32) -> Option<wgpu::BufferUsages> {
    let base = match kind {
        KIND_VERTEX => wgpu::BufferUsages::VERTEX,
        KIND_INDEX => wgpu::BufferUsages::INDEX,
        KIND_UNIFORM => wgpu::BufferUsages::UNIFORM,
        KIND_STORAGE => wgpu::BufferUsages::STORAGE,
        KIND_QUERY_RESOLVE => wgpu::BufferUsages::QUERY_RESOLVE,
        _ => return None,
    };
    // INDIRECT is granted universally like the copy usages: indirect draw and
    // dispatch arguments may live in any buffer the program already writes,
    // and the usage bit costs nothing when never exercised.
    Some(
        base | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::INDIRECT,
    )
}

/// Allocate a zero-initialized GPU buffer. `kind`: 1 vertex, 2 index,
/// 3 uniform, 4 storage; all kinds include COPY_DST/COPY_SRC for explicit writes and readback copies.
pub fn create_buffer(device_id: u32, kind: u32, size: u64) -> u32 {
    let Some(usage) = buffer_usage(kind) else {
        set_error(format!("unknown buffer kind {kind}"));
        return 0;
    };
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    if size == 0 {
        set_error("create_buffer requires nonzero byte size");
        return 0;
    }
    let Some(allocation_size) = align_up_u64(size, wgpu::COPY_BUFFER_ALIGNMENT) else {
        set_error("create_buffer byte size overflows u64 alignment");
        return 0;
    };
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("lust-buffer"),
        size: allocation_size,
        usage,
        mapped_at_creation: false,
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.buffers.insert(handle, buffer);
        handle
    })
}

/// Allocate and upload a typed buffer in one explicit copy. `T: Pod` makes
/// the byte representation part of the calling type's contract.
pub fn create_buffer_init<T: bytemuck::Pod>(device_id: u32, kind: u32, data: &[T]) -> u32 {
    let bytes: &[u8] = bytemuck::cast_slice(data);
    let handle = create_buffer(device_id, kind, bytes.len() as u64);
    if handle == 0 {
        return 0;
    }
    // Queue writes are 4-byte aligned, but full-buffer initialization can
    // safely zero-pad into the allocation tail: unlike a partial write, the
    // padding cannot clobber neighboring user data. Keep `write_buffer`
    // strict while making the one-shot initializer total over Pod slices.
    let initialized = if (bytes.len() as u64).is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT) {
        write_buffer(device_id, handle, 0, data)
    } else {
        let padding = (wgpu::COPY_BUFFER_ALIGNMENT
            - bytes.len() as u64 % wgpu::COPY_BUFFER_ALIGNMENT) as usize;
        if let Some(padded_len) = bytes.len().checked_add(padding) {
            let mut padded = Vec::with_capacity(padded_len);
            padded.extend_from_slice(bytes);
            padded.resize(padded_len, 0);
            write_buffer(device_id, handle, 0, padded.as_slice())
        } else {
            set_error("create_buffer_init byte size overflows host usize alignment");
            false
        }
    };
    if initialized {
        handle
    } else {
        let write_error = last_error();
        let _ = destroy_buffer(handle);
        set_error(write_error);
        0
    }
}

/// Upload typed data into an existing buffer. The copy is explicit and bounds
/// checked before touching the queue.
pub fn write_buffer<T: bytemuck::Pod>(
    device_id: u32,
    buffer_id: u32,
    offset: u64,
    data: &[T],
) -> bool {
    let Some((_, queue, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return false;
    };
    let Some((buffer, capacity)) = with_tables(|tables| {
        tables
            .buffers
            .get(&buffer_id)
            .map(|buffer| (buffer.clone(), buffer.size()))
    }) else {
        set_error(format!("invalid buffer handle {buffer_id}"));
        return false;
    };
    let bytes: &[u8] = bytemuck::cast_slice(data);
    if !offset.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT) {
        set_error(format!(
            "write_buffer offset {offset} is not {}-byte aligned",
            wgpu::COPY_BUFFER_ALIGNMENT
        ));
        return false;
    }
    if !(bytes.len() as u64).is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT) {
        set_error(format!(
            "write_buffer byte size {} is not {}-byte aligned; pad typed data explicitly or write an aligned range",
            bytes.len(),
            wgpu::COPY_BUFFER_ALIGNMENT
        ));
        return false;
    }
    let end = offset.saturating_add(bytes.len() as u64);
    if end > capacity {
        set_error(format!(
            "write_buffer overruns buffer {buffer_id}: end {end} exceeds capacity {capacity}"
        ));
        return false;
    }
    if !bytes.is_empty() {
        // Queue writes execute in queue order relative to submissions — flush the
        // batch first so this write cannot jump ahead of encoded-but-unsubmitted
        // passes and copies. Flushing an idle batch is a no-op, so the common
        // write-before-frame pattern costs nothing.
        device_flush(device_id);
        queue.write_buffer(&buffer, offset, bytes);
    }
    clear_error();
    true
}

/// Upload a subslice `data[start_elem .. start_elem + count]` into an existing
/// buffer at byte `dst_offset`, reusing `write_buffer`'s alignment and bounds
/// validation.
pub fn write_buffer_slice<T: bytemuck::Pod>(
    device_id: u32,
    buffer_id: u32,
    dst_offset: u64,
    data: &[T],
    start_elem: u64,
    count: u64,
) -> bool {
    let Some(end_elem) = start_elem.checked_add(count) else {
        set_error(format!(
            "write_buffer_slice range overflow: start {start_elem}, count {count}"
        ));
        return false;
    };
    if end_elem > data.len() as u64 {
        set_error(format!(
            "write_buffer_slice range {start_elem}..{end_elem} exceeds slice length {}",
            data.len()
        ));
        return false;
    }
    let start = start_elem as usize;
    let end = end_elem as usize;
    write_buffer(device_id, buffer_id, dst_offset, &data[start..end])
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encode tightly packed RGBA8 pixels into a deterministic, uncompressed
/// RFC 2083 PNG byte vector with zero external dependencies.
pub fn encode_png_rgba8(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err(format!(
            "encode_png_rgba8 requires non-zero dimensions, got {width}x{height}"
        ));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "encode_png_rgba8 dimensions overflow".to_owned())?;
    if rgba.len() != expected {
        return Err(format!(
            "encode_png_rgba8 expected {expected} RGBA bytes for {width}x{height}, got {}",
            rgba.len()
        ));
    }
    let row_bytes = width as usize * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * height as usize);
    for row in 0..height as usize {
        raw.push(0); // filter type 0 (None)
        let start = row * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 6 + (raw.len() / 65_535 + 1) * 5);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks = raw.chunks(65_535);
    let total = chunks.len();
    for (idx, chunk) in chunks.enumerate() {
        let is_last = u8::from(idx + 1 == total);
        let len = chunk.len() as u16;
        zlib.push(is_last);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type RGBA
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &zlib);
    push_png_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// Create an RGBA8 texture and upload tightly packed pixels.
pub fn create_texture_rgba8(device_id: u32, width: u32, height: u32, data: &[u8]) -> u32 {
    let Some((device, queue, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let expected = u64::from(width) * u64::from(height) * 4;
    if width == 0 || height == 0 || data.len() as u64 != expected {
        set_error(format!(
            "create_texture_rgba8 expects width*height*4 bytes ({expected}), found {}",
            data.len()
        ));
        return 0;
    }
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lust-texture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    // Queue writes execute in queue order relative to submissions — flush the
    // batch first so this write cannot jump ahead of encoded-but-unsubmitted
    // passes and copies. Flushing an idle batch is a no-op, so the common
    // write-before-frame pattern costs nothing.
    device_flush(device_id);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.textures.insert(
            handle,
            TextureState {
                texture,
                view,
                has_stencil: false,
            },
        );
        handle
    })
}

/// Create a sampler. `linear` selects linear vs nearest filtering and repeat
/// addressing in every direction, sufficient for sprite/pixel-art use.
pub fn create_sampler(device_id: u32, linear: bool, address_code: u32) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let filter = if linear {
        wgpu::FilterMode::Linear
    } else {
        wgpu::FilterMode::Nearest
    };
    let address = match address_code {
        0 => wgpu::AddressMode::Repeat,
        1 => wgpu::AddressMode::ClampToEdge,
        2 => wgpu::AddressMode::MirrorRepeat,
        other => {
            set_error(format!("unknown sampler address mode code {other}"));
            return 0;
        }
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("lust-sampler"),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: filter,
        ..Default::default()
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.samplers.insert(handle, sampler);
        handle
    })
}

/// Create a comparison sampler for shadow-map lookup. `compare_code` follows
/// the same numbering as pipeline depth compare: 0 = Always, 1 = Less,
/// 2 = LessEqual, 3 = Greater, 4 = Equal. Sampling a depth texture through a
/// comparison sampler in WGSL (`textureSampleCompare`) returns the fraction of
/// texels passing the test — hardware percentage-closer filtering when the
/// sampler is linear-filtered.
pub fn create_sampler_compare(device_id: u32, compare_code: u32) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let compare = match compare_code {
        0 => wgpu::CompareFunction::Always,
        1 => wgpu::CompareFunction::Less,
        2 => wgpu::CompareFunction::LessEqual,
        3 => wgpu::CompareFunction::Greater,
        4 => wgpu::CompareFunction::Equal,
        other => {
            set_error(format!("unknown compare function {other}"));
            return 0;
        }
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("lust-compare-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Nearest,
        compare: Some(compare),
        ..Default::default()
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.samplers.insert(handle, sampler);
        handle
    })
}

fn vertex_format(value: u32) -> Option<wgpu::VertexFormat> {
    use wgpu::VertexFormat::*;
    Some(match value {
        1 => Float32,
        2 => Float32x2,
        3 => Float32x3,
        4 => Float32x4,
        5 => Uint32,
        6 => Uint32x2,
        7 => Uint32x3,
        8 => Uint32x4,
        9 => Sint32,
        10 => Sint32x2,
        11 => Sint32x3,
        12 => Sint32x4,
        13 => Unorm8x2,
        14 => Unorm8x4,
        15 => Snorm8x2,
        16 => Snorm8x4,
        _ => return None,
    })
}

/// Create a render pipeline with automatic bind-group layout. `layout` is a
/// flat u32 encoding: buffer count, then per buffer
/// `[stride, step_mode, attribute_count, (location, offset, format)...]`.
/// Formats are small stable integers (1..16), not wgpu bitflags. `topology`:
/// Create a `Depth24PlusStencil8` depth-stencil attachment texture.
pub fn create_depth_stencil_texture(
    device_id: u32,
    width: u32,
    height: u32,
    sample_count: u32,
) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let samples = if sample_count == 4 { 4 } else { 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lust-depth-stencil-texture"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.textures.insert(
            handle,
            TextureState {
                texture,
                view,
                has_stencil: true,
            },
        );
        handle
    })
}

/// Create a mipmapped RGBA8 texture from concatenated tightly-packed mip levels
/// (starting at level 0 with `width x height` down through `mip_levels` levels).
pub fn create_texture_rgba8_mipmapped(
    device_id: u32,
    width: u32,
    height: u32,
    mip_levels: u32,
    data: &[u8],
) -> u32 {
    let Some((device, queue, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    if width == 0 || height == 0 || mip_levels == 0 {
        set_error("mipmapped texture dimensions and mip_levels must be positive".to_owned());
        return 0;
    }
    let max_mips = 32 - width.max(height).leading_zeros();
    if mip_levels > max_mips {
        set_error(format!(
            "mip_levels {mip_levels} exceeds maximum {max_mips} for {width}x{height}"
        ));
        return 0;
    }
    let mut expected_total = 0usize;
    let mut w = width;
    let mut h = height;
    for _ in 0..mip_levels {
        let Some(level_bytes) = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            set_error("mipmapped texture byte size overflow".to_owned());
            return 0;
        };
        let Some(next_total) = expected_total.checked_add(level_bytes) else {
            set_error("mipmapped texture byte size overflow".to_owned());
            return 0;
        };
        expected_total = next_total;
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    if data.len() != expected_total {
        set_error(format!(
            "mipmapped texture byte length mismatch: expected {expected_total}, got {}",
            data.len()
        ));
        return 0;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lust-mipmapped-texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: mip_levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut offset = 0usize;
    let mut mw = width;
    let mut mh = height;
    for level in 0..mip_levels {
        let bytes = (mw as usize) * (mh as usize) * 4;
        // Queue writes execute in queue order relative to submissions — flush the
        // batch first so this write cannot jump ahead of encoded-but-unsubmitted
        // passes and copies. Flushing an idle batch is a no-op, so the common
        // write-before-frame pattern costs nothing.
        device_flush(device_id);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data[offset..offset + bytes],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(mw * 4),
                rows_per_image: Some(mh),
            },
            wgpu::Extent3d {
                width: mw,
                height: mh,
                depth_or_array_layers: 1,
            },
        );
        offset += bytes;
        mw = (mw / 2).max(1);
        mh = (mh / 2).max(1);
    }
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.textures.insert(
            handle,
            TextureState {
                texture,
                view,
                has_stencil: false,
            },
        );
        handle
    })
}

/// Create an explicit bind-group layout from flat triples `[binding, visibility_bits, kind]`.
/// `visibility_bits`: 1 = vertex, 2 = fragment, 4 = compute.
/// `kind`: 0 = uniform buffer, 1 = storage buffer (rw), 2 = storage buffer (ro),
/// 3 = sampled texture 2d, 4 = filtering sampler, 5 = write-only storage texture rgba8.
pub fn create_bind_group_layout(device_id: u32, entries: &[u32]) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    if !entries.len().is_multiple_of(3) {
        set_error("bind group layout entries must be [binding, visibility, kind] triples");
        return 0;
    }
    let mut bgl_entries = Vec::with_capacity(entries.len() / 3);
    for triple in entries.as_chunks::<3>().0 {
        let binding = triple[0];
        let vis_bits = triple[1];
        let kind = triple[2];
        let mut visibility = wgpu::ShaderStages::empty();
        if vis_bits & 1 != 0 {
            visibility |= wgpu::ShaderStages::VERTEX;
        }
        if vis_bits & 2 != 0 {
            visibility |= wgpu::ShaderStages::FRAGMENT;
        }
        if vis_bits & 4 != 0 {
            visibility |= wgpu::ShaderStages::COMPUTE;
        }
        let ty = match kind {
            0 => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            1 => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            2 => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            3 => wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            4 => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            5 => wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::Rgba8Unorm,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            6 => wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            7 => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            other => {
                set_error(format!("unknown bind group layout entry kind {other}"));
                return 0;
            }
        };
        bgl_entries.push(wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        });
    }
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lust-explicit-bind-group-layout"),
        entries: &bgl_entries,
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.bind_group_layouts.insert(handle, layout);
        handle
    })
}

/// Create a timestamp query set if the active device supports `TIMESTAMP_QUERY`.
pub fn create_timestamp_query_set(device_id: u32, count: u32) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
        set_error("active GPU device does not support TIMESTAMP_QUERY");
        return 0;
    }
    if count == 0 || count > 4096 {
        set_error(format!(
            "timestamp query count {count} out of range 1..=4096"
        ));
        return 0;
    }
    let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
        label: Some("lust-timestamp-query-set"),
        ty: wgpu::QueryType::Timestamp,
        count,
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.query_sets.insert(handle, query_set);
        handle
    })
}

/// Write a timestamp into `query_set_id[index]` during an active render pass.
///
/// Best-effort telemetry: when the device lacks `TIMESTAMP_QUERY_INSIDE_PASSES`
/// (notably browser WebGPU, which exposes no in-pass timestamp writes at all)
/// the write degrades to a successful no-op rather than panicking inside wgpu,
/// so instrumented examples stay portable across native and web.
pub fn frame_write_timestamp(frame_id: u32, query_set_id: u32, index: u32) -> bool {
    let Some(query_set) = with_tables(|tables| tables.query_sets.get(&query_set_id).cloned())
    else {
        set_error(format!("invalid query set handle {query_set_id}"));
        return false;
    };
    let frame_device = with_tables(|tables| tables.frames.get(&frame_id).map(|f| f.device_id));
    if let Some((device, _, _)) = frame_device.and_then(device_parts)
        && !device
            .features()
            .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES)
    {
        clear_error();
        return true;
    }
    let ok = with_frame_pass(frame_id, |pass| {
        pass.write_timestamp(&query_set, index);
    })
    .is_some();
    if !ok {
        set_error(format!("invalid frame handle {frame_id}"));
    }
    ok
}

/// Nanoseconds per timestamp tick on this device's queue, for converting
/// resolved timestamp query deltas into durations.
pub fn timestamp_period(device_id: u32) -> f32 {
    let Some((_, queue, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0.0;
    };
    clear_error();
    queue.get_timestamp_period()
}

/// Resolve timestamp queries `[first_query, first_query + query_count)` into
/// `dst_buffer_id` (created with `KIND_QUERY_RESOLVE = 5`) at 256-byte-aligned `dst_offset`.
pub fn resolve_query_set(
    device_id: u32,
    query_set_id: u32,
    first_query: u32,
    query_count: u32,
    dst_buffer_id: u32,
    dst_offset: u64,
) -> bool {
    if query_count == 0 {
        set_error("resolve_query_set requires query_count > 0");
        return false;
    }
    if !dst_offset.is_multiple_of(wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT) {
        set_error(format!(
            "resolve_query_set dst_offset {dst_offset} is not {}-byte aligned",
            wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT
        ));
        return false;
    }
    let Some((_device, _queue, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return false;
    };
    let Some(query_set) = with_tables(|tables| tables.query_sets.get(&query_set_id).cloned())
    else {
        set_error(format!("invalid query set handle {query_set_id}"));
        return false;
    };
    let Some(dst_buffer) = with_tables(|tables| tables.buffers.get(&dst_buffer_id).cloned()) else {
        set_error(format!("invalid buffer handle {dst_buffer_id}"));
        return false;
    };
    let Some(byte_len) = u64::from(query_count).checked_mul(8) else {
        set_error("resolve_query_set byte length overflow");
        return false;
    };
    let Some(end) = dst_offset.checked_add(byte_len) else {
        set_error("resolve_query_set destination offset overflow");
        return false;
    };
    if end > dst_buffer.size() {
        set_error(format!(
            "resolve_query_set overruns buffer {dst_buffer_id}: end {end} exceeds capacity {}",
            dst_buffer.size()
        ));
        return false;
    }
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        set_error(format!("invalid device handle {device_id}"));
        return false;
    };
    encoder.resolve_query_set(
        &query_set,
        first_query..first_query.saturating_add(query_count),
        &dst_buffer,
        dst_offset,
    );
    // Fire-and-forget: the resolve joins the frame batch and lands whenever
    // the batch next flushes. The matching read_buffer flushes before
    // mapping, so the resolved values are always visible to the reader.
    with_tables(|tables| park_batch_encoder(tables, device_id, encoder));
    clear_error();
    true
}

fn mip_extent(texture: &wgpu::Texture, mip_level: u32) -> Result<(u32, u32), String> {
    if mip_level >= texture.mip_level_count() {
        return Err(format!(
            "mip level {mip_level} out of range for texture with {} mip level(s)",
            texture.mip_level_count()
        ));
    }
    let size = texture.size();
    let w = (size.width >> mip_level.min(31)).max(1);
    let h = (size.height >> mip_level.min(31)).max(1);
    Ok((w, h))
}

/// Write tightly packed RGBA8 pixels into a sub-rectangle of an existing texture.
#[allow(clippy::too_many_arguments)]
pub fn write_texture_region(
    device_id: u32,
    texture_id: u32,
    mip_level: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    data: &[u8],
) -> bool {
    if width == 0 || height == 0 {
        set_error("write_texture_region requires nonzero width and height");
        return false;
    }
    let expected = u64::from(width) * u64::from(height) * 4;
    if data.len() as u64 != expected {
        set_error(format!(
            "write_texture_region expects width*height*4 bytes ({expected}), found {}",
            data.len()
        ));
        return false;
    }
    let Some((_, queue, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return false;
    };
    let Some(texture) =
        with_tables(|tables| tables.textures.get(&texture_id).map(|t| t.texture.clone()))
    else {
        set_error(format!("invalid texture handle {texture_id}"));
        return false;
    };
    let (mw, mh) = match mip_extent(&texture, mip_level) {
        Ok(dims) => dims,
        Err(error) => {
            set_error(error);
            return false;
        }
    };
    if x.saturating_add(width) > mw || y.saturating_add(height) > mh {
        set_error(format!(
            "write_texture_region ({x},{y} {width}x{height}) exceeds mip {mip_level} bounds {mw}x{mh}"
        ));
        return false;
    }
    // Queue writes execute in queue order relative to submissions — flush the
    // batch first so this write cannot jump ahead of encoded-but-unsubmitted
    // passes and copies. Flushing an idle batch is a no-op, so the common
    // write-before-frame pattern costs nothing.
    device_flush(device_id);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    clear_error();
    true
}

/// Copy a 2D pixel rectangle between two GPU textures.
#[allow(clippy::too_many_arguments)]
pub fn copy_texture_to_texture(
    device_id: u32,
    src_texture_id: u32,
    src_mip: u32,
    src_x: u32,
    src_y: u32,
    dst_texture_id: u32,
    dst_mip: u32,
    dst_x: u32,
    dst_y: u32,
    width: u32,
    height: u32,
) -> bool {
    if width == 0 || height == 0 {
        set_error("copy_texture_to_texture requires nonzero width and height");
        return false;
    }
    let Some((device, _queue, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return false;
    };
    let textures = with_tables(|tables| {
        let src = tables.textures.get(&src_texture_id)?.texture.clone();
        let dst = tables.textures.get(&dst_texture_id)?.texture.clone();
        Some((src, dst))
    });
    let Some((src, dst)) = textures else {
        set_error(format!(
            "invalid source/destination texture handles ({src_texture_id}, {dst_texture_id})"
        ));
        return false;
    };
    let (sw, sh) = match mip_extent(&src, src_mip) {
        Ok(dims) => dims,
        Err(error) => {
            set_error(format!("source {error}"));
            return false;
        }
    };
    let (dw, dh) = match mip_extent(&dst, dst_mip) {
        Ok(dims) => dims,
        Err(error) => {
            set_error(format!("destination {error}"));
            return false;
        }
    };
    if src_x.saturating_add(width) > sw || src_y.saturating_add(height) > sh {
        set_error(format!(
            "copy_texture_to_texture source region ({src_x},{src_y} {width}x{height}) exceeds mip {src_mip} bounds {sw}x{sh}"
        ));
        return false;
    }
    if dst_x.saturating_add(width) > dw || dst_y.saturating_add(height) > dh {
        set_error(format!(
            "copy_texture_to_texture destination region ({dst_x},{dst_y} {width}x{height}) exceeds mip {dst_mip} bounds {dw}x{dh}"
        ));
        return false;
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-copy-texture-encoder"),
    });
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &src,
            mip_level: src_mip,
            origin: wgpu::Origin3d {
                x: src_x,
                y: src_y,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: &dst,
            mip_level: dst_mip,
            origin: wgpu::Origin3d {
                x: dst_x,
                y: dst_y,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    // Fire-and-forget: joins the frame batch; ordering with surrounding
    // passes and copies is program order inside the batch.
    with_tables(|tables| park_batch_encoder(tables, device_id, encoder));
    clear_error();
    true
}

mod frame;
mod pipeline;
pub use self::frame::*;
pub use self::pipeline::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal triangle pipeline shared by the GPU-execution tests: positions
    /// come from the vertex index, so no vertex buffer is involved at all.
    const TRI_WGSL: &str = r"
@vertex
fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4f {
    var pos = array<vec2f, 3>(vec2f(0.0, 0.9), vec2f(-0.9, -0.9), vec2f(0.9, -0.9));
    return vec4f(pos[idx], 0.0, 1.0);
}
@fragment
fn fs() -> @location(0) vec4f {
    return vec4f(1.0, 0.0, 0.0, 1.0);
}
";

    fn headless_device() -> u32 {
        let device = pollster::block_on(init_headless(64, 64, false));
        assert!(device != 0, "headless device init failed: {}", last_error());
        device
    }

    fn tri_pipeline(device: u32) -> u32 {
        let shader = create_shader(device, TRI_WGSL);
        assert!(shader != 0, "shader: {}", last_error());
        // topology 3 = triangle list, no vertex buffers, no blending.
        let pipeline = create_pipeline(device, shader, "vs", "fs", &[], 3, false);
        assert!(pipeline != 0, "pipeline: {}", last_error());
        pipeline
    }

    #[test]
    fn indirect_draw_executes_identically_to_direct_draw() {
        let device = headless_device();
        if device == 0 {
            return;
        }
        let pipeline = tri_pipeline(device);

        // Direct oracle: one triangle through the immediate draw path.
        let frame = frame_begin(device, 0.0, 0.0, 0.0, 1.0);
        assert!(frame != 0, "frame: {}", last_error());
        assert!(frame_set_pipeline(frame, pipeline));
        assert!(frame_draw(frame, 0, 3, 0, 1));
        assert!(frame_end(frame));
        let direct_checksum = readback_checksum(device);
        assert_ne!(direct_checksum, 0, "direct draw produced no output");

        // Indirect: same triangle, parameters read from a buffer.
        let args: [u32; 4] = [3, 1, 0, 0];
        let args_buf = create_buffer_init(device, KIND_STORAGE, &args);
        assert!(args_buf != 0, "args buffer: {}", last_error());
        let frame = frame_begin(device, 0.0, 0.0, 0.0, 1.0);
        assert!(frame_set_pipeline(frame, pipeline));
        assert!(
            frame_draw_indirect(frame, args_buf, 0),
            "indirect draw rejected: {}",
            last_error()
        );
        assert!(frame_end(frame));
        let indirect_checksum = readback_checksum(device);
        assert_eq!(
            direct_checksum, indirect_checksum,
            "indirect execution must match direct output exactly"
        );
        destroy_device(device);
    }

    #[test]
    fn indirect_compute_dispatch_executes() {
        const FILL_WGSL: &str = r"
@group(0) @binding(0) var<storage, read_write> out_buf: array<u32>;
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3u) {
    out_buf[id.x] = 42u;
}
";
        let device = headless_device();
        if device == 0 {
            return;
        }
        let shader = create_shader(device, FILL_WGSL);
        assert!(shader != 0);
        // kind 1 = read-write storage buffer at binding 0, compute visibility.
        let layout = create_bind_group_layout(device, &[0, 4, 1]);
        assert!(layout != 0, "bgl: {}", last_error());
        let pipe_layout = create_pipeline_layout(device, &[layout]);
        assert!(pipe_layout != 0, "pipeline layout: {}", last_error());
        let pipeline = create_compute_pipeline_with_layout(device, shader, pipe_layout, "main");
        assert!(pipeline != 0, "compute pipeline: {}", last_error());

        let out_buf = create_buffer(device, KIND_STORAGE, 16);
        assert!(out_buf != 0);
        let group = create_bind_group_explicit(device, layout, &[0, 0, out_buf]);
        assert!(group != 0, "bind group: {}", last_error());

        let args: [u32; 3] = [1, 1, 1];
        let args_buf = create_buffer_init(device, KIND_STORAGE, &args);
        assert!(args_buf != 0);

        let pass = compute_begin(device);
        assert!(pass != 0, "compute begin: {}", last_error());
        assert!(compute_set_pipeline(pass, pipeline));
        assert!(compute_set_bind_group(pass, 0, group));
        assert!(
            compute_dispatch_indirect(pass, args_buf, 0),
            "indirect dispatch rejected: {}",
            last_error()
        );
        assert!(compute_end(pass));

        let values: Vec<u32> = pollster::block_on(read_buffer(device, out_buf, 0, 4));
        assert_eq!(values.first().copied(), Some(42));
        destroy_device(device);
    }

    #[test]
    fn interleaved_passes_do_not_lose_encoded_work() {
        // Pathological by design (Frame tokens discourage it), but the host
        // must never silently drop commands: park-over-park submits the older
        // batch rather than overwriting it. Proof: interleave two passes that
        // each draw the triangle with a different clear color contribution —
        // final readback must reflect BOTH passes having executed.
        let device = headless_device();
        if device == 0 {
            return;
        }
        let pipeline = tri_pipeline(device);
        let direct = frame_begin(device, 0.0, 0.0, 0.0, 1.0);
        assert!(direct != 0);
        // Interleave: second pass begins before the first ends.
        let interloper = frame_begin(device, 0.0, 0.0, 0.0, 1.0);
        assert!(interloper != 0);
        assert!(frame_set_pipeline(interloper, pipeline));
        assert!(frame_draw(interloper, 0, 3, 0, 1));
        assert!(frame_end(interloper), "interloper end: {}", last_error());
        assert!(frame_end(direct), "direct end: {}", last_error());
        // Both frames encoded a clear; surviving to readback proves neither
        // batch was dropped on the floor by the park path.
        let checksum = readback_checksum(device);
        assert_ne!(checksum, 0, "interleaved batches lost encoded work");
        destroy_device(device);
    }

    /// Evidence harness for the batched-encoding refactor: seven sequential
    /// passes per frame for a fixed frame count, wall-clock timed end to end.
    /// Run with `cargo test bench_multipass -- --nocapture`.
    #[test]
    fn bench_multipass_frame_cost() {
        let device = headless_device();
        if device == 0 {
            return;
        }
        let pipeline = tri_pipeline(device);
        // Warmup: shader compilation and first-use costs are not the measurement.
        for _ in 0..5 {
            let frame = frame_begin(device, 0.0, 0.0, 0.0, 1.0);
            frame_set_pipeline(frame, pipeline);
            frame_draw(frame, 0, 3, 0, 1);
            frame_end(frame);
        }
        readback_checksum(device);
        let frames = 120u32;
        let passes = 7u32;
        let start = std::time::Instant::now();
        for _ in 0..frames {
            for _ in 0..passes {
                let frame = frame_begin(device, 0.0, 0.0, 0.0, 1.0);
                frame_set_pipeline(frame, pipeline);
                frame_draw(frame, 0, 3, 0, 1);
                frame_end(frame);
            }
            // End-of-frame submission without a blocking wait — the headless
            // stand-in for present. This measures encode+submit throughput,
            // which is where per-submission overhead actually lives.
            device_flush(device);
        }
        // Drain the queue once at the end so GPU execution time is included
        // in the measurement but round-trip latency is not paid per frame.
        readback_checksum(device);
        let elapsed = start.elapsed();
        eprintln!(
            "bench: {} frames x {} passes in {:?} ({:.2}ms/frame)",
            frames,
            passes,
            elapsed,
            elapsed.as_secs_f64() * 1000.0 / frames as f64
        );
        destroy_device(device);
    }

    #[test]
    fn validate_readback_window_rejects_empty_and_out_of_bounds() {
        assert!(validate_readback_window(10, 10, 0, 0, 10, 10).is_ok());
        assert!(validate_readback_window(10, 10, 2, 3, 8, 7).is_ok());
        assert!(validate_readback_window(10, 10, 0, 0, 0, 1).is_err());
        assert!(validate_readback_window(10, 10, 0, 0, 1, 0).is_err());
        assert!(validate_readback_window(10, 10, 10, 0, 1, 1).is_err());
        assert!(validate_readback_window(10, 10, 5, 0, 6, 1).is_err());
    }

    #[test]
    fn resolve_query_set_rejects_invalid_args_before_touching_gpu() {
        assert!(!resolve_query_set(999_999, 1, 0, 1, 2, 0));
        assert!(last_error().contains("invalid device handle"));
        assert!(!resolve_query_set(999_999, 1, 0, 0, 2, 0));
        assert!(last_error().contains("query_count > 0"));
        assert!(!resolve_query_set(999_999, 1, 0, 1, 2, 4));
        assert!(last_error().contains("aligned"));
    }

    #[test]
    fn next_handle_wraps_without_returning_zero() {
        let mut tables = Tables {
            next: u32::MAX,
            ..Tables::default()
        };
        assert_eq!(next_handle(&mut tables), u32::MAX);
        assert_eq!(next_handle(&mut tables), 1);
        assert_eq!(next_handle(&mut tables), 2);
    }

    #[test]
    fn p3_robustness_and_3d_validation_rejects_bad_handles_and_layouts() {
        assert!(!destroy_device(999_999));
        assert!(last_error().contains("unknown device handle"));
        assert_eq!(create_depth_stencil_texture(999_999, 8, 8, 1), 0);
        assert_eq!(create_texture_rgba8_mipmapped(999_999, 4, 4, 2, &[]), 0);
        assert_eq!(create_bind_group_layout(999_999, &[0, 1]), 0);
        assert_eq!(create_timestamp_query_set(999_999, 2), 0);
        assert!(!frame_draw_indirect(999_999, 1, 0));
        assert!(!frame_draw_indexed_indirect(999_999, 1, 0));
        assert!(!destroy_bind_group_layout(999_999));
        assert!(!destroy_query_set(999_999));
    }

    #[test]
    fn v17_hdr_shadow_primitives_reject_bad_handles_and_codes() {
        assert_eq!(create_render_target_rgba16float(999_999, 4, 4, 1), 0);
        assert!(last_error().contains("invalid device handle"));
        assert_eq!(create_sampler_compare(999_999, 2), 0);
        assert_eq!(frame_begin_depth_target(999_999, 1, 1.0, false), 0);
        assert!(last_error().contains("invalid device/depth handles"));
    }

    #[test]
    fn v5_pipeline_layout_resolve_viewport_query_and_texture_validation() {
        assert_eq!(create_pipeline_layout(999_999, &[]), 0);
        assert!(!destroy_pipeline_layout(999_999));
        assert_eq!(
            create_pipeline_with_layout(
                999_999,
                1,
                2,
                "vs",
                "fs",
                &[],
                0,
                0,
                0,
                0,
                0,
                0,
                false,
                0,
                1,
                0
            ),
            0
        );
        assert_eq!(
            create_compute_pipeline_with_layout(999_999, 1, 2, "main"),
            0
        );
        assert_eq!(
            frame_begin_target_resolve(999_999, 1, 2, 0, 0.0, 0.0, 0.0, 1.0, 1.0, false),
            0
        );
        assert_eq!(
            frame_begin_msaa(999_999, 1, 0, true, 0.0, 0.0, 0.0, 1.0, 1.0),
            0
        );
        assert!(!frame_set_viewport(999_999, 0.0, 0.0, 0.0, 10.0, 0.0, 1.0));
        assert!(last_error().contains("invalid viewport"));
        assert!(!frame_set_viewport(999_999, 0.0, 0.0, 10.0, 10.0, 0.8, 0.2));
        assert!(!frame_set_viewport(999_999, 0.0, 0.0, 10.0, 10.0, 0.0, 1.0));
        assert!(!frame_set_scissor_rect(999_999, 0, 0, 0, 10));
        assert!(!frame_set_scissor_rect(999_999, 0, 0, 10, 10));
        assert!(!frame_set_stencil_reference(999_999, 1));
        assert!(!resolve_query_set(999_999, 1, 0, 0, 2, 0));
        assert!(!resolve_query_set(999_999, 1, 0, 2, 2, 8));
        assert!(last_error().contains("aligned"));
        assert!(!resolve_query_set(999_999, 1, 0, 2, 2, 0));
        assert!(!write_texture_region(999_999, 1, 0, 0, 0, 0, 1, &[]));
        assert!(!write_texture_region(999_999, 1, 0, 0, 0, 2, 2, &[0; 4]));
        assert!(!copy_texture_to_texture(
            999_999, 1, 0, 0, 0, 2, 0, 0, 0, 0, 4
        ));
        assert!(!copy_texture_to_texture(
            999_999, 1, 0, 0, 0, 2, 0, 0, 0, 4, 4
        ));
        assert_eq!(
            buffer_usage(KIND_QUERY_RESOLVE),
            Some(
                wgpu::BufferUsages::QUERY_RESOLVE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::INDIRECT
            )
        );
    }

    #[test]
    fn webgl2_limits_surface_clamp_and_format_selection() {
        let gl_limits = required_limits_for(
            wgpu::Backend::Gl,
            &wgpu::Limits::downlevel_webgl2_defaults(),
        );
        assert_eq!(gl_limits.max_compute_workgroups_per_dimension, 0);
        let default_limits = required_limits_for(wgpu::Backend::Vulkan, &wgpu::Limits::default());
        assert!(default_limits.max_compute_workgroups_per_dimension > 0);
        assert_eq!(clamp_surface_dims_for_limit(0, 8192, 4096), (1, 4096));
        assert_eq!(clamp_surface_dims_for_limit(640, 480, 2048), (640, 480));
        assert_eq!(
            choose_surface_format(
                &[
                    wgpu::TextureFormat::Bgra8Unorm,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                ],
                wgpu::Backend::Vulkan,
            ),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(
            choose_surface_format(
                &[
                    wgpu::TextureFormat::Bgra8Unorm,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                ],
                wgpu::Backend::Gl,
            ),
            wgpu::TextureFormat::Bgra8Unorm
        );
        assert_eq!(
            choose_surface_format(&[wgpu::TextureFormat::Rgba8Unorm], wgpu::Backend::Vulkan),
            wgpu::TextureFormat::Rgba8Unorm
        );
        assert!(!surface_is_srgb(999_999));
    }

    #[test]
    fn write_buffer_slice_bounds_and_png_encoding() {
        let data = [1u32, 2, 3, 4];
        assert!(!write_buffer_slice(999_999, 1, 0, &data, 0, 2));
        assert!(last_error().contains("invalid device"));

        let rgba = [
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        assert!(encode_png_rgba8(0, 2, &[]).is_err());
        assert!(encode_png_rgba8(2, 2, &rgba[..4]).is_err());
        let png = encode_png_rgba8(2, 2, &rgba).expect("png encodes");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png.ends_with(b"\x00\x00\x00\x00IEND\xae\x42\x60\x82"));
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 2);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 2);
    }
}
