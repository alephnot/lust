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

struct DeviceState {
    device: wgpu::Device,
    queue: wgpu::Queue,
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

async fn create_instance() -> wgpu::Instance {
    let descriptor = wgpu::InstanceDescriptor {
        backends: instance_backends(),
        ..Default::default()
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
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .map_err(|error| format!("request_device failed: {error}"))?;
    device.on_uncaptured_error(Box::new(|err| {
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
    let (_adapter, device, queue) = match fallback_retry {
        Ok(parts) => parts,
        Err(error) => {
            set_error(error);
            return 0;
        }
    };
    let (texture, view) =
        create_headless_target(&device, width, height, wgpu::TextureFormat::Rgba8UnormSrgb);
    insert_device(DeviceState {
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
    let format = capabilities
        .formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| capabilities.formats.first().copied())
        .unwrap_or(wgpu::TextureFormat::Rgba8UnormSrgb);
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
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (canvas_id, width, height);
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
        let instance = create_instance().await;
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
    Some(base | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC)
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
        queue.write_buffer(&buffer, offset, bytes);
    }
    clear_error();
    true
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
pub fn create_sampler(device_id: u32, linear: bool) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let filter = if linear {
        wgpu::FilterMode::Linear
    } else {
        wgpu::FilterMode::Nearest
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("lust-sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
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

/// Create a bind group against an explicit layout handle.
pub fn create_bind_group_explicit(device_id: u32, layout_id: u32, entries: &[u32]) -> u32 {
    let Some(layout) = with_tables(|tables| tables.bind_group_layouts.get(&layout_id).cloned())
    else {
        set_error(format!("invalid bind group layout handle {layout_id}"));
        return 0;
    };
    create_bind_group_with_layout(device_id, layout, entries)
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
pub fn frame_write_timestamp(frame_id: u32, query_set_id: u32, index: u32) -> bool {
    let Some(query_set) = with_tables(|tables| tables.query_sets.get(&query_set_id).cloned())
    else {
        set_error(format!("invalid query set handle {query_set_id}"));
        return false;
    };
    let ok = with_frame_pass(frame_id, |pass| {
        pass.write_timestamp(&query_set, index);
    })
    .is_some();
    if !ok {
        set_error(format!("invalid frame handle {frame_id}"));
    }
    ok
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
    let Some((device, queue, _)) = device_parts(device_id) else {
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
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-resolve-query-encoder"),
    });
    encoder.resolve_query_set(
        &query_set,
        first_query..first_query.saturating_add(query_count),
        &dst_buffer,
        dst_offset,
    );
    queue.submit([encoder.finish()]);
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
    let Some((device, queue, _)) = device_parts(device_id) else {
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
    queue.submit([encoder.finish()]);
    clear_error();
    true
}

/// Create an explicit pipeline layout from an ordered slice of bind-group layout handles.
pub fn create_pipeline_layout(device_id: u32, bind_group_layout_ids: &[u32]) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let resolved = with_tables(|tables| -> Result<Vec<wgpu::BindGroupLayout>, String> {
        let mut out = Vec::with_capacity(bind_group_layout_ids.len());
        for &id in bind_group_layout_ids {
            let Some(layout) = tables.bind_group_layouts.get(&id).cloned() else {
                return Err(format!("invalid bind group layout handle {id}"));
            };
            out.push(layout);
        }
        Ok(out)
    });
    let bgls = match resolved {
        Ok(bgls) => bgls,
        Err(error) => {
            set_error(error);
            return 0;
        }
    };
    let refs: Vec<&wgpu::BindGroupLayout> = bgls.iter().collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("lust-pipeline-layout"),
        bind_group_layouts: &refs,
        push_constant_ranges: &[],
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.pipeline_layouts.insert(handle, layout);
        handle
    })
}

/// Create a depth attachment texture (`depth_format`: 1 = Depth32Float, 2 = Depth24Plus, 3 = Depth24PlusStencil8).
pub fn create_depth_texture(
    device_id: u32,
    width: u32,
    height: u32,
    depth_format: u32,
    sample_count: u32,
) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let format = match depth_format {
        1 => wgpu::TextureFormat::Depth32Float,
        2 => wgpu::TextureFormat::Depth24Plus,
        3 => wgpu::TextureFormat::Depth24PlusStencil8,
        other => {
            set_error(format!("unknown depth format {other}"));
            return 0;
        }
    };
    let samples = if sample_count == 4 { 4 } else { 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lust-depth-texture"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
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
                has_stencil: false,
            },
        );
        handle
    })
}

/// Create an RGBA8 render-to-texture color target usable across multi-pass rendering.
pub fn create_render_target_rgba8(
    device_id: u32,
    width: u32,
    height: u32,
    sample_count: u32,
) -> u32 {
    let Some((device, _, format)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let samples = if sample_count == 4 { 4 } else { 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lust-render-target"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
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
                has_stencil: false,
            },
        );
        handle
    })
}

/// Create an RGBA8 storage texture writable by compute shaders and readable by samplers.
pub fn create_storage_texture_rgba8(device_id: u32, width: u32, height: u32) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lust-storage-texture"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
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
                has_stencil: false,
            },
        );
        handle
    })
}

/// Create a render pipeline with default 2D state (delegating to [`create_pipeline_3d`]).
///
/// Topology codes:
/// 0 triangle-list, 1 triangle-strip, 2 line-list, 3 line-strip, 4 point-list.
pub fn create_pipeline(
    device_id: u32,
    shader_id: u32,
    vs_entry: &str,
    fs_entry: &str,
    layout: &[u32],
    topology: u32,
    alpha_blend: bool,
) -> u32 {
    let strip_fmt = if matches!(topology, 1 | 3) { 1 } else { 0 };
    create_pipeline_3d(
        device_id,
        shader_id,
        vs_entry,
        fs_entry,
        layout,
        topology,
        strip_fmt,
        0,
        0,
        u32::from(alpha_blend),
        0,
        false,
        0,
        1,
    )
}

/// Create a configurable 3D render pipeline.
///
/// - `strip_index_format`: 0 = None, 1 = Uint32, 2 = Uint16
/// - `cull_mode`: 0 = None, 1 = Front, 2 = Back
/// - `front_face`: 0 = Ccw, 1 = Cw
/// - `blend_mode`: 0 = Replace, 1 = AlphaBlending, 2 = Additive, 3 = Multiply
/// - `depth_format`: 0 = None, 1 = Depth32Float, 2 = Depth24Plus, 3 = Depth24PlusStencil8
/// - `depth_compare`: 0 = Always, 1 = Less, 2 = LessEqual, 3 = Greater, 4 = Equal
/// - `sample_count`: 1 or 4 (MSAA)
/// - `pipeline_layout_id`: explicit layout handle, or `0` for automatic layout inference
#[allow(clippy::too_many_arguments)]
pub fn create_pipeline_with_layout(
    device_id: u32,
    shader_id: u32,
    pipeline_layout_id: u32,
    vs_entry: &str,
    fs_entry: &str,
    layout: &[u32],
    topology: u32,
    strip_index_format_code: u32,
    cull_mode_code: u32,
    front_face_code: u32,
    blend_mode_code: u32,
    depth_format_code: u32,
    depth_write: bool,
    depth_compare_code: u32,
    sample_count: u32,
) -> u32 {
    let Some((device, _, format)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let Some(shader) = with_tables(|tables| tables.shaders.get(&shader_id).cloned()) else {
        set_error(format!("invalid shader handle {shader_id}"));
        return 0;
    };
    let explicit_layout = if pipeline_layout_id == 0 {
        None
    } else {
        let Some(pl) =
            with_tables(|tables| tables.pipeline_layouts.get(&pipeline_layout_id).cloned())
        else {
            set_error(format!(
                "invalid pipeline layout handle {pipeline_layout_id}"
            ));
            return 0;
        };
        Some(pl)
    };
    struct VertexBufferSpec {
        stride: u64,
        step_mode: wgpu::VertexStepMode,
        attributes: Vec<wgpu::VertexAttribute>,
    }

    let parse_layout = || -> Result<Vec<VertexBufferSpec>, String> {
        if layout.is_empty() {
            return Ok(Vec::new());
        }
        let count = layout[0] as usize;
        let mut index = 1usize;
        // Do not preallocate from untrusted u32 counts: a malformed layout
        // must never turn validation itself into a huge allocation request.
        let mut buffers = Vec::new();
        for buffer_index in 0..count {
            if index + 3 > layout.len() {
                return Err(format!("pipeline layout ends inside buffer {buffer_index}"));
            }
            let stride = u64::from(layout[index]);
            let step_mode = match layout[index + 1] {
                0 => wgpu::VertexStepMode::Vertex,
                1 => wgpu::VertexStepMode::Instance,
                other => return Err(format!("unknown vertex step mode {other}")),
            };
            let attr_count = layout[index + 2] as usize;
            index += 3;
            let Some(attr_words) = attr_count.checked_mul(3) else {
                return Err(format!(
                    "pipeline layout attribute count overflows usize for buffer {buffer_index}"
                ));
            };
            let Some(attr_end) = index.checked_add(attr_words) else {
                return Err(format!(
                    "pipeline layout attribute range overflows usize for buffer {buffer_index}"
                ));
            };
            if attr_end > layout.len() {
                return Err(format!(
                    "pipeline layout ends inside attributes for buffer {buffer_index}"
                ));
            }
            let mut attributes = Vec::new();
            for _ in 0..attr_count {
                let shader_location = layout[index];
                let offset = u64::from(layout[index + 1]);
                let format = vertex_format(layout[index + 2])
                    .ok_or_else(|| format!("unknown vertex format {}", layout[index + 2]))?;
                attributes.push(wgpu::VertexAttribute {
                    format,
                    offset,
                    shader_location,
                });
                index += 3;
            }
            buffers.push(VertexBufferSpec {
                stride,
                step_mode,
                attributes,
            });
        }
        if index != layout.len() {
            return Err(format!(
                "pipeline layout has {} trailing u32 values",
                layout.len() - index
            ));
        }
        Ok(buffers)
    };
    let buffer_specs = match parse_layout() {
        Ok(buffers) => buffers,
        Err(error) => {
            set_error(error);
            return 0;
        }
    };
    let layouts = buffer_specs
        .iter()
        .map(|spec| wgpu::VertexBufferLayout {
            array_stride: spec.stride,
            step_mode: spec.step_mode,
            attributes: spec.attributes.as_slice(),
        })
        .collect::<Vec<_>>();
    let primitive_topology = match topology {
        0 => wgpu::PrimitiveTopology::TriangleList,
        1 => wgpu::PrimitiveTopology::TriangleStrip,
        2 => wgpu::PrimitiveTopology::LineList,
        3 => wgpu::PrimitiveTopology::LineStrip,
        4 => wgpu::PrimitiveTopology::PointList,
        other => {
            set_error(format!("unknown primitive topology {other}"));
            return 0;
        }
    };
    let strip_index_format = match strip_index_format_code {
        0 => None,
        1 => Some(wgpu::IndexFormat::Uint32),
        2 => Some(wgpu::IndexFormat::Uint16),
        other => {
            set_error(format!("unknown strip index format {other}"));
            return 0;
        }
    };
    let cull_mode = match cull_mode_code {
        0 => None,
        1 => Some(wgpu::Face::Front),
        2 => Some(wgpu::Face::Back),
        other => {
            set_error(format!("unknown cull mode {other}"));
            return 0;
        }
    };
    let front_face = match front_face_code {
        0 => wgpu::FrontFace::Ccw,
        1 => wgpu::FrontFace::Cw,
        other => {
            set_error(format!("unknown front face {other}"));
            return 0;
        }
    };
    let blend = match blend_mode_code {
        0 => None,
        1 => Some(wgpu::BlendState::ALPHA_BLENDING),
        2 => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        3 => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::DstAlpha,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        other => {
            set_error(format!("unknown blend mode {other}"));
            return 0;
        }
    };
    let depth_compare = match depth_compare_code {
        0 => wgpu::CompareFunction::Always,
        1 => wgpu::CompareFunction::Less,
        2 => wgpu::CompareFunction::LessEqual,
        3 => wgpu::CompareFunction::Greater,
        4 => wgpu::CompareFunction::Equal,
        other => {
            set_error(format!("unknown depth compare {other}"));
            return 0;
        }
    };
    let depth_stencil = match depth_format_code {
        0 => None,
        1 => Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: depth_write,
            depth_compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        2 => Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth24Plus,
            depth_write_enabled: depth_write,
            depth_compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        3 => Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth24PlusStencil8,
            depth_write_enabled: depth_write,
            depth_compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        other => {
            set_error(format!("unknown depth format {other}"));
            return 0;
        }
    };
    let samples = if sample_count == 4 { 4 } else { 1 };
    let color_target = Some(wgpu::ColorTargetState {
        format,
        blend,
        write_mask: wgpu::ColorWrites::ALL,
    });
    let targets = [color_target];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("lust-render-pipeline"),
        layout: explicit_layout.as_ref(),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &layouts,
        },
        primitive: wgpu::PrimitiveState {
            topology: primitive_topology,
            strip_index_format,
            front_face,
            cull_mode,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil,
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(fs_entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview: None,
        cache: None,
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.pipelines.insert(handle, pipeline);
        handle
    })
}

/// Create a configurable 3D render pipeline with an automatic bind-group layout.
#[allow(clippy::too_many_arguments)]
pub fn create_pipeline_3d(
    device_id: u32,
    shader_id: u32,
    vs_entry: &str,
    fs_entry: &str,
    layout: &[u32],
    topology: u32,
    strip_index_format_code: u32,
    cull_mode_code: u32,
    front_face_code: u32,
    blend_mode_code: u32,
    depth_format_code: u32,
    depth_write: bool,
    depth_compare_code: u32,
    sample_count: u32,
) -> u32 {
    create_pipeline_with_layout(
        device_id,
        shader_id,
        0,
        vs_entry,
        fs_entry,
        layout,
        topology,
        strip_index_format_code,
        cull_mode_code,
        front_face_code,
        blend_mode_code,
        depth_format_code,
        depth_write,
        depth_compare_code,
        sample_count,
    )
}

/// Create a compute pipeline with an explicit `pipeline_layout_id` (`0` selects automatic layout).
pub fn create_compute_pipeline_with_layout(
    device_id: u32,
    shader_id: u32,
    pipeline_layout_id: u32,
    entry_point: &str,
) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let Some(shader) = with_tables(|tables| tables.shaders.get(&shader_id).cloned()) else {
        set_error(format!("invalid shader handle {shader_id}"));
        return 0;
    };
    let explicit_layout = if pipeline_layout_id == 0 {
        None
    } else {
        let Some(pl) =
            with_tables(|tables| tables.pipeline_layouts.get(&pipeline_layout_id).cloned())
        else {
            set_error(format!(
                "invalid pipeline layout handle {pipeline_layout_id}"
            ));
            return 0;
        };
        Some(pl)
    };
    if entry_point.is_empty() {
        set_error("compute pipeline entry point must be nonempty");
        return 0;
    }
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("lust-compute-pipeline"),
        layout: explicit_layout.as_ref(),
        module: &shader,
        entry_point: Some(entry_point),
        compilation_options: Default::default(),
        cache: None,
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.compute_pipelines.insert(handle, pipeline);
        handle
    })
}

/// Create a compute pipeline with an automatic bind-group layout.
pub fn create_compute_pipeline(device_id: u32, shader_id: u32, entry_point: &str) -> u32 {
    create_compute_pipeline_with_layout(device_id, shader_id, 0, entry_point)
}

/// Create a bind group for a pipeline's automatic layout. Entries are flat
/// triples `[kind, binding, handle]`: kind 0 buffer, 1 texture view, 2 sampler.
pub fn create_bind_group(
    device_id: u32,
    pipeline_id: u32,
    layout_index: u32,
    entries: &[u32],
) -> u32 {
    let Some(pipeline) = with_tables(|tables| tables.pipelines.get(&pipeline_id).cloned()) else {
        set_error(format!("invalid render pipeline handle {pipeline_id}"));
        return 0;
    };
    create_bind_group_with_layout(
        device_id,
        pipeline.get_bind_group_layout(layout_index),
        entries,
    )
}

/// Create a bind group for a compute pipeline's automatic layout.
pub fn create_compute_bind_group(
    device_id: u32,
    pipeline_id: u32,
    layout_index: u32,
    entries: &[u32],
) -> u32 {
    let Some(pipeline) = with_tables(|tables| tables.compute_pipelines.get(&pipeline_id).cloned())
    else {
        set_error(format!("invalid compute pipeline handle {pipeline_id}"));
        return 0;
    };
    create_bind_group_with_layout(
        device_id,
        pipeline.get_bind_group_layout(layout_index),
        entries,
    )
}

fn create_bind_group_with_layout(
    device_id: u32,
    layout: wgpu::BindGroupLayout,
    entries: &[u32],
) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    if entries.len() % 3 != 0 {
        set_error("bind group entries must be flat [kind, binding, handle] triples");
        return 0;
    }
    let mut buffers = Vec::new();
    let mut textures = Vec::new();
    let mut samplers = Vec::new();
    let mut resource_specs = Vec::with_capacity(entries.len() / 3);
    let resolved = with_tables(|tables| -> Result<(), String> {
        for triple in entries.as_chunks::<3>().0 {
            let [kind, binding, handle] = *triple;
            match kind {
                0 => {
                    let Some(buffer) = tables.buffers.get(&handle).cloned() else {
                        return Err(format!("invalid buffer handle {handle} in bind group"));
                    };
                    buffers.push(buffer);
                    resource_specs.push((kind, binding, buffers.len() - 1));
                }
                1 => {
                    let Some(texture) = tables
                        .textures
                        .get(&handle)
                        .map(|texture| texture.view.clone())
                    else {
                        return Err(format!("invalid texture handle {handle} in bind group"));
                    };
                    textures.push(texture);
                    resource_specs.push((kind, binding, textures.len() - 1));
                }
                2 => {
                    let Some(sampler) = tables.samplers.get(&handle).cloned() else {
                        return Err(format!("invalid sampler handle {handle} in bind group"));
                    };
                    samplers.push(sampler);
                    resource_specs.push((kind, binding, samplers.len() - 1));
                }
                other => return Err(format!("unknown bind group entry kind {other}")),
            }
        }
        Ok(())
    });
    if let Err(error) = resolved {
        set_error(error);
        return 0;
    }
    let mut bind_entries = Vec::with_capacity(resource_specs.len());
    for (kind, binding, index) in resource_specs {
        let resource = match kind {
            0 => buffers[index].as_entire_binding(),
            1 => wgpu::BindingResource::TextureView(&textures[index]),
            2 => wgpu::BindingResource::Sampler(&samplers[index]),
            _ => unreachable!("validated above"),
        };
        bind_entries.push(wgpu::BindGroupEntry { binding, resource });
    }
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lust-bind-group"),
        layout: &layout,
        entries: &bind_entries,
    });
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.bind_groups.insert(handle, group);
        handle
    })
}

fn frame_begin_impl(device_id: u32, offscreen: bool, r: f32, g: f32, b: f32, a: f32) -> u32 {
    let frame_parts = with_tables(|tables| {
        let Some(state) = tables.devices.get(&device_id) else {
            tables.error = format!("invalid device handle {device_id}");
            return None;
        };
        if !offscreen && let Some(surface) = &state.surface {
            let texture = match surface.get_current_texture() {
                Ok(texture) => texture,
                Err(_) => {
                    if let Some(config) = &state.surface_config {
                        surface.configure(&state.device, config);
                    }
                    match surface.get_current_texture() {
                        Ok(texture) => texture,
                        Err(error) => {
                            tables.error = format!("surface acquire failed: {error}");
                            return None;
                        }
                    }
                }
            };
            let view = texture
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            Some((state.device.clone(), Some(texture), view))
        } else {
            state
                .target_view
                .clone()
                .map(|view| (state.device.clone(), None, view))
        }
    });
    let Some((device, surface_texture, view)) = frame_parts else {
        if last_error().is_empty() {
            set_error(format!("invalid device handle {device_id}"));
        }
        return 0;
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-frame-encoder"),
    });
    let pass = encoder
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lust-render-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: r as f64,
                        g: g as f64,
                        b: b as f64,
                        a: a as f64,
                    }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        })
        .forget_lifetime();
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.frames.insert(
            handle,
            FrameState {
                device_id,
                encoder: Some(encoder),
                pass: Some(pass),
                surface_texture,
                _view: view,
            },
        );
        handle
    })
}

/// Begin a render pass targeting an explicit color texture with optional MSAA
/// `resolve_texture_id` (`0` = none) and optional depth/stencil `depth_texture_id`
/// (`0` = none), supporting multi-pass `LoadOp::Load`.
#[allow(clippy::too_many_arguments)]
pub fn frame_begin_target_resolve(
    device_id: u32,
    color_texture_id: u32,
    resolve_texture_id: u32,
    depth_texture_id: u32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    clear_depth: f32,
    load_existing: bool,
) -> u32 {
    let parts = with_tables(|tables| {
        let device = tables.devices.get(&device_id)?.device.clone();
        let color_view = tables.textures.get(&color_texture_id)?.view.clone();
        let resolve_view = if resolve_texture_id == 0 {
            None
        } else {
            Some(tables.textures.get(&resolve_texture_id)?.view.clone())
        };
        let depth = if depth_texture_id == 0 {
            None
        } else {
            let tex = tables.textures.get(&depth_texture_id)?;
            Some((tex.view.clone(), tex.has_stencil))
        };
        Some((device, color_view, resolve_view, depth))
    });
    let Some((device, color_view, resolve_view, depth)) = parts else {
        set_error(format!(
            "invalid device/target/resolve/depth handles ({device_id}, {color_texture_id}, {resolve_texture_id}, {depth_texture_id})"
        ));
        return 0;
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-target-frame-encoder"),
    });
    let color_ops = wgpu::Operations {
        load: if load_existing {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color {
                r: r as f64,
                g: g as f64,
                b: b as f64,
                a: a as f64,
            })
        },
        store: wgpu::StoreOp::Store,
    };
    let depth_stencil_attachment =
        depth
            .as_ref()
            .map(|(dv, has_stencil)| wgpu::RenderPassDepthStencilAttachment {
                view: dv,
                depth_ops: Some(wgpu::Operations {
                    load: if load_existing {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(clear_depth)
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: (*has_stencil).then_some(wgpu::Operations {
                    load: if load_existing {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(0)
                    },
                    store: wgpu::StoreOp::Store,
                }),
            });
    let pass = encoder
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lust-target-render-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color_view,
                resolve_target: resolve_view.as_ref(),
                ops: color_ops,
                depth_slice: None,
            })],
            depth_stencil_attachment,
            timestamp_writes: None,
            occlusion_query_set: None,
        })
        .forget_lifetime();
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.frames.insert(
            handle,
            FrameState {
                device_id,
                encoder: Some(encoder),
                pass: Some(pass),
                surface_texture: None,
                _view: color_view,
            },
        );
        handle
    })
}

/// Begin a render pass targeting an explicit color texture (and optional depth
/// texture when `depth_texture_id != 0`), supporting multi-pass `LoadOp::Load`.
#[allow(clippy::too_many_arguments)]
pub fn frame_begin_target(
    device_id: u32,
    color_texture_id: u32,
    depth_texture_id: u32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    clear_depth: f32,
    load_existing: bool,
) -> u32 {
    frame_begin_target_resolve(
        device_id,
        color_texture_id,
        0,
        depth_texture_id,
        r,
        g,
        b,
        a,
        clear_depth,
        load_existing,
    )
}

/// Begin an MSAA render pass rendering into `msaa_texture_id` and resolving
/// directly into the device's surface (or offscreen target when `offscreen = true`).
#[allow(clippy::too_many_arguments)]
pub fn frame_begin_msaa(
    device_id: u32,
    msaa_texture_id: u32,
    depth_texture_id: u32,
    offscreen: bool,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    clear_depth: f32,
) -> u32 {
    let parts = with_tables(|tables| {
        let state = tables.devices.get(&device_id)?;
        let msaa_view = tables.textures.get(&msaa_texture_id)?.view.clone();
        let depth = if depth_texture_id == 0 {
            None
        } else {
            let tex = tables.textures.get(&depth_texture_id)?;
            Some((tex.view.clone(), tex.has_stencil))
        };
        let (surface_texture, resolve_view) = if !offscreen && let Some(surface) = &state.surface {
            let texture = match surface.get_current_texture() {
                Ok(texture) => texture,
                Err(_) => {
                    if let Some(config) = &state.surface_config {
                        surface.configure(&state.device, config);
                    }
                    match surface.get_current_texture() {
                        Ok(texture) => texture,
                        Err(error) => {
                            tables.error = format!("surface acquire failed: {error}");
                            return None;
                        }
                    }
                }
            };
            let view = texture
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            (Some(texture), view)
        } else {
            (None, state.target_view.clone()?)
        };
        Some((
            state.device.clone(),
            surface_texture,
            msaa_view,
            resolve_view,
            depth,
        ))
    });
    let Some((device, surface_texture, msaa_view, resolve_view, depth)) = parts else {
        if last_error().is_empty() {
            set_error(format!(
                "invalid device/msaa/depth handles ({device_id}, {msaa_texture_id}, {depth_texture_id})"
            ));
        }
        return 0;
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-msaa-frame-encoder"),
    });
    let depth_stencil_attachment =
        depth
            .as_ref()
            .map(|(dv, has_stencil)| wgpu::RenderPassDepthStencilAttachment {
                view: dv,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_depth),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: (*has_stencil).then_some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Store,
                }),
            });
    let pass = encoder
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lust-msaa-render-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &msaa_view,
                resolve_target: Some(&resolve_view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: r as f64,
                        g: g as f64,
                        b: b as f64,
                        a: a as f64,
                    }),
                    store: wgpu::StoreOp::Discard,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment,
            timestamp_writes: None,
            occlusion_query_set: None,
        })
        .forget_lifetime();
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.frames.insert(
            handle,
            FrameState {
                device_id,
                encoder: Some(encoder),
                pass: Some(pass),
                surface_texture,
                _view: resolve_view,
            },
        );
        handle
    })
}

/// Set the active render-pass viewport rectangle and depth range (`0.0..=1.0`).
pub fn frame_set_viewport(
    frame_id: u32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    min_depth: f32,
    max_depth: f32,
) -> bool {
    if ![x, y, width, height, min_depth, max_depth]
        .iter()
        .all(|v| v.is_finite())
        || width <= 0.0
        || height <= 0.0
        || min_depth < 0.0
        || max_depth > 1.0
        || min_depth > max_depth
    {
        set_error(
            "invalid viewport parameters (require finite values, width/height > 0, 0 <= min_depth <= max_depth <= 1)",
        );
        return false;
    }
    if with_frame_pass(frame_id, |pass| {
        pass.set_viewport(x, y, width, height, min_depth, max_depth)
    })
    .is_none()
    {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

/// Set the active render-pass scissor rectangle.
pub fn frame_set_scissor_rect(frame_id: u32, x: u32, y: u32, width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        set_error("scissor rectangle requires nonzero width and height");
        return false;
    }
    if with_frame_pass(frame_id, |pass| pass.set_scissor_rect(x, y, width, height)).is_none() {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

/// Set the active render-pass stencil reference value.
pub fn frame_set_stencil_reference(frame_id: u32, reference: u32) -> bool {
    if with_frame_pass(frame_id, |pass| pass.set_stencil_reference(reference)).is_none() {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

/// Issue an indirect draw call using parameters stored in `buffer_id` at `offset`.
pub fn frame_draw_indirect(frame_id: u32, buffer_id: u32, offset: u64) -> bool {
    let Some(buffer) = with_tables(|tables| tables.buffers.get(&buffer_id).cloned()) else {
        set_error(format!("invalid buffer handle {buffer_id}"));
        return false;
    };
    let ok = with_frame_pass(frame_id, |pass| {
        pass.draw_indirect(&buffer, offset);
    })
    .is_some();
    if !ok {
        set_error(format!("invalid frame handle {frame_id}"));
    }
    ok
}

/// Issue an indirect indexed draw call using parameters stored in `buffer_id` at `offset`.
pub fn frame_draw_indexed_indirect(frame_id: u32, buffer_id: u32, offset: u64) -> bool {
    let Some(buffer) = with_tables(|tables| tables.buffers.get(&buffer_id).cloned()) else {
        set_error(format!("invalid buffer handle {buffer_id}"));
        return false;
    };
    let ok = with_frame_pass(frame_id, |pass| {
        pass.draw_indexed_indirect(&buffer, offset);
    })
    .is_some();
    if !ok {
        set_error(format!("invalid frame handle {frame_id}"));
    }
    ok
}

/// Begin a frame rendering to the canvas/surface when present (or the
/// offscreen target for a headless device).
pub fn frame_begin(device_id: u32, r: f32, g: f32, b: f32, a: f32) -> u32 {
    frame_begin_impl(device_id, false, r, g, b, a)
}

/// Begin a frame rendering to the device's offscreen readback target. Canvas
/// devices allocate this target in the exact surface format, making it a
/// faithful rendering oracle for automated browser tests.
pub fn frame_begin_offscreen(device_id: u32, r: f32, g: f32, b: f32, a: f32) -> u32 {
    frame_begin_impl(device_id, true, r, g, b, a)
}

fn with_frame_pass<R>(
    frame_id: u32,
    f: impl FnOnce(&mut wgpu::RenderPass<'static>) -> R,
) -> Option<R> {
    with_tables(|tables| {
        tables
            .frames
            .get_mut(&frame_id)
            .and_then(|frame| frame.pass.as_mut().map(f))
    })
}

pub fn frame_set_pipeline(frame_id: u32, pipeline_id: u32) -> bool {
    let Some(pipeline) = with_tables(|tables| tables.pipelines.get(&pipeline_id).cloned()) else {
        set_error(format!("invalid pipeline handle {pipeline_id}"));
        return false;
    };
    if with_frame_pass(frame_id, |pass| pass.set_pipeline(&pipeline)).is_none() {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

pub fn frame_set_vertex_buffer(frame_id: u32, slot: u32, buffer_id: u32) -> bool {
    let Some(buffer) = with_tables(|tables| tables.buffers.get(&buffer_id).cloned()) else {
        set_error(format!("invalid buffer handle {buffer_id}"));
        return false;
    };
    if with_frame_pass(frame_id, |pass| {
        pass.set_vertex_buffer(slot, buffer.slice(..))
    })
    .is_none()
    {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

pub fn frame_set_index_buffer(frame_id: u32, buffer_id: u32, format: u32) -> bool {
    let Some(buffer) = with_tables(|tables| tables.buffers.get(&buffer_id).cloned()) else {
        set_error(format!("invalid buffer handle {buffer_id}"));
        return false;
    };
    let format = match format {
        0 => wgpu::IndexFormat::Uint16,
        1 => wgpu::IndexFormat::Uint32,
        other => {
            set_error(format!("unknown index format {other}"));
            return false;
        }
    };
    if with_frame_pass(frame_id, |pass| {
        pass.set_index_buffer(buffer.slice(..), format)
    })
    .is_none()
    {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

pub fn frame_set_bind_group(frame_id: u32, index: u32, group_id: u32) -> bool {
    let Some(group) = with_tables(|tables| tables.bind_groups.get(&group_id).cloned()) else {
        set_error(format!("invalid bind group handle {group_id}"));
        return false;
    };
    if with_frame_pass(frame_id, |pass| pass.set_bind_group(index, &group, &[])).is_none() {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

pub fn frame_draw(
    frame_id: u32,
    vertex_start: u32,
    vertex_end: u32,
    instance_start: u32,
    instance_end: u32,
) -> bool {
    if vertex_end < vertex_start || instance_end < instance_start {
        set_error("draw ranges must have end >= start");
        return false;
    }
    if with_frame_pass(frame_id, |pass| {
        pass.draw(vertex_start..vertex_end, instance_start..instance_end)
    })
    .is_none()
    {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

pub fn frame_draw_indexed(
    frame_id: u32,
    index_start: u32,
    index_end: u32,
    base_vertex: i32,
    instance_start: u32,
    instance_end: u32,
) -> bool {
    if index_end < index_start || instance_end < instance_start {
        set_error("indexed draw ranges must have end >= start");
        return false;
    }
    if with_frame_pass(frame_id, |pass| {
        pass.draw_indexed(
            index_start..index_end,
            base_vertex,
            instance_start..instance_end,
        )
    })
    .is_none()
    {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    }
    clear_error();
    true
}

/// Finish the frame, submit its command buffer, and present when the device
/// owns a canvas surface. The frame handle is consumed either way.
pub fn frame_end(frame_id: u32) -> bool {
    let Some(frame) = with_tables(|tables| tables.frames.remove(&frame_id)) else {
        set_error(format!("invalid or closed frame handle {frame_id}"));
        return false;
    };
    let device_queue = with_tables(|tables| {
        tables
            .devices
            .get(&frame.device_id)
            .map(|state| (state.device.clone(), state.queue.clone()))
    });
    let Some((device, queue)) = device_queue else {
        set_error(format!("invalid device handle {}", frame.device_id));
        return false;
    };
    drop(frame.pass);
    let Some(encoder) = frame.encoder else {
        set_error("frame encoder was already consumed");
        return false;
    };
    queue.submit([encoder.finish()]);
    if let Some(texture) = frame.surface_texture {
        texture.present();
    } else {
        // Headless targets still benefit from a device poll in native tests;
        // on wasm this is a no-op by design.
        let _ = device.poll(wgpu::PollType::Poll);
    }
    clear_error();
    true
}

/// Begin a compute pass. Like `Frame`, the returned handle is move-only at
/// the Lust layer and consumed by `compute_end`.
pub fn compute_begin(device_id: u32) -> u32 {
    let Some((device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-compute-encoder"),
    });
    let pass = encoder
        .begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("lust-compute-pass"),
            timestamp_writes: None,
        })
        .forget_lifetime();
    clear_error();
    with_tables(|tables| {
        let handle = next_handle(tables);
        tables.compute_passes.insert(
            handle,
            ComputeState {
                device_id,
                encoder: Some(encoder),
                pass: Some(pass),
            },
        );
        handle
    })
}

fn with_compute_pass<R>(
    pass_id: u32,
    f: impl FnOnce(&mut wgpu::ComputePass<'static>) -> R,
) -> Option<R> {
    with_tables(|tables| {
        tables
            .compute_passes
            .get_mut(&pass_id)
            .and_then(|compute| compute.pass.as_mut().map(f))
    })
}

pub fn compute_set_pipeline(pass_id: u32, pipeline_id: u32) -> bool {
    let Some(pipeline) = with_tables(|tables| tables.compute_pipelines.get(&pipeline_id).cloned())
    else {
        set_error(format!("invalid compute pipeline handle {pipeline_id}"));
        return false;
    };
    if with_compute_pass(pass_id, |pass| pass.set_pipeline(&pipeline)).is_none() {
        set_error(format!("invalid or closed compute pass handle {pass_id}"));
        return false;
    }
    clear_error();
    true
}

pub fn compute_set_bind_group(pass_id: u32, index: u32, group_id: u32) -> bool {
    let Some(group) = with_tables(|tables| tables.bind_groups.get(&group_id).cloned()) else {
        set_error(format!("invalid bind group handle {group_id}"));
        return false;
    };
    if with_compute_pass(pass_id, |pass| pass.set_bind_group(index, &group, &[])).is_none() {
        set_error(format!("invalid or closed compute pass handle {pass_id}"));
        return false;
    }
    clear_error();
    true
}

pub fn compute_dispatch(pass_id: u32, x: u32, y: u32, z: u32) -> bool {
    if x == 0 || y == 0 || z == 0 {
        set_error("compute dispatch dimensions must be nonzero");
        return false;
    }
    if with_compute_pass(pass_id, |pass| pass.dispatch_workgroups(x, y, z)).is_none() {
        set_error(format!("invalid or closed compute pass handle {pass_id}"));
        return false;
    }
    clear_error();
    true
}

/// Finish and submit a compute pass. The handle is consumed either way, so
/// a failed submission cannot be accidentally repeated or interleaved.
pub fn compute_end(pass_id: u32) -> bool {
    let Some(compute) = with_tables(|tables| tables.compute_passes.remove(&pass_id)) else {
        set_error(format!("invalid or closed compute pass handle {pass_id}"));
        return false;
    };
    let device_queue = with_tables(|tables| {
        tables
            .devices
            .get(&compute.device_id)
            .map(|state| (state.device.clone(), state.queue.clone()))
    });
    let Some((device, queue)) = device_queue else {
        set_error(format!("invalid device handle {}", compute.device_id));
        return false;
    };
    drop(compute.pass);
    let Some(encoder) = compute.encoder else {
        set_error("compute encoder was already consumed");
        return false;
    };
    queue.submit([encoder.finish()]);
    let _ = device.poll(wgpu::PollType::Poll);
    clear_error();
    true
}

struct ReadbackCopy {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
}

fn validate_readback_window(
    target_width: u32,
    target_height: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("readback checksum windows require nonzero width and height".to_owned());
    }
    if x >= target_width
        || y >= target_height
        || width > target_width - x
        || height > target_height - y
    {
        return Err(format!(
            "readback window {x},{y} {width}x{height} exceeds target {target_width}x{target_height}"
        ));
    }
    Ok(())
}

fn encode_readback_copy(
    device_id: u32,
    x: u32,
    y: u32,
    req_width: u32,
    req_height: u32,
) -> Result<ReadbackCopy, String> {
    let Some((device, queue, texture, width, height)) = with_tables(|tables| {
        tables.devices.get(&device_id).and_then(|state| {
            state.target_texture.clone().map(|texture| {
                (
                    state.device.clone(),
                    state.queue.clone(),
                    texture,
                    state.width,
                    state.height,
                )
            })
        })
    }) else {
        return Err(format!(
            "device {device_id} has no headless readback target"
        ));
    };
    // Validate bounds before allocating a staging buffer or submitting a copy.
    validate_readback_window(width, height, x, y, req_width, req_height)?;
    let bytes_per_row64 = u64::from(width) * 4;
    let Some(padded64) = align_up_u64(
        bytes_per_row64,
        u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
    ) else {
        return Err("readback row size overflows u64".to_owned());
    };
    if padded64 > u64::from(u32::MAX) {
        return Err(format!("readback row size {padded64} exceeds u32::MAX"));
    }
    let padded = padded64 as u32;
    let Some(read_size) = padded64.checked_mul(u64::from(height)) else {
        return Err("readback byte size overflows u64".to_owned());
    };
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("lust-readback"),
        size: read_size.max(4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-readback-encoder"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    Ok(ReadbackCopy {
        device,
        buffer,
        width,
        height,
        padded_bytes_per_row: padded,
    })
}

fn checksum_mapped_copy_window(
    copy: &ReadbackCopy,
    view: &[u8],
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<u64, String> {
    validate_readback_window(copy.width, copy.height, x, y, width, height)?;
    let bytes_per_row = copy.width as usize * 4;
    let padded = copy.padded_bytes_per_row as usize;
    let mut hash = 0xcbf29ce484222325u64;
    for row in y..(y + height) {
        let start = row as usize * padded + x as usize * 4;
        let end = start + width as usize * 4;
        debug_assert!(end <= row as usize * padded + bytes_per_row);
        for byte in &view[start..end] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    Ok(hash)
}

#[derive(Default)]
struct MapCallbackState {
    result: Option<Result<(), String>>,
    waker: Option<std::task::Waker>,
}

fn lock_map_callback_state(
    state: &std::sync::Mutex<MapCallbackState>,
) -> std::sync::MutexGuard<'_, MapCallbackState> {
    // The callback/poll critical sections never panic, so poisoning is not
    // actionable state corruption. Recover the guard rather than turning a
    // GPU readback into a second panic if a future edit does panic there.
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

async fn wait_for_buffer_map(buffer: &wgpu::Buffer, device: &wgpu::Device) -> Result<(), String> {
    let state = std::sync::Arc::new(std::sync::Mutex::new(MapCallbackState::default()));
    let callback_state = state.clone();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        let mapped = result.map_err(|error| format!("readback map failed: {error}"));
        let waker = {
            let mut guard = lock_map_callback_state(&callback_state);
            guard.result = Some(mapped);
            guard.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    });
    std::future::poll_fn(|cx| {
        {
            let mut guard = lock_map_callback_state(&state);
            if let Some(result) = guard.result.take() {
                return std::task::Poll::Ready(result);
            }
            guard.waker = Some(cx.waker().clone());
        }
        // On native targets, block until the GPU submission finishes and then
        // re-check the callback result immediately: returning Pending after a
        // non-blocking Poll could otherwise park `block-on` forever. On wasm
        // the browser event loop owns callbacks and Wait is a no-op.
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Err(error) = device.poll(wgpu::PollType::Wait) {
                return std::task::Poll::Ready(Err(format!("device poll failed: {error}")));
            }
            if let Some(result) = lock_map_callback_state(&state).result.take() {
                return std::task::Poll::Ready(result);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = device.poll(wgpu::PollType::Poll);
        }
        std::task::Poll::Pending
    })
    .await
}

/// Copy a typed range out of a GPU buffer through an explicitly allocated
/// MAP_READ staging buffer. `offset` must be 4-byte aligned, matching WebGPU's
/// buffer-copy rule; the host pads its allocations so the final partial word
/// of a typed range remains readable without overrunning the source.
pub async fn read_buffer<T: bytemuck::Pod>(
    device_id: u32,
    buffer_id: u32,
    offset: u64,
    count: u32,
) -> Vec<T> {
    let element_size = std::mem::size_of::<T>() as u64;
    if element_size == 0 || count == 0 {
        set_error("read_buffer requires a nonzero-sized Pod type and nonzero count");
        return Vec::new();
    }
    if !offset.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT) {
        set_error(format!(
            "read_buffer offset {offset} is not {}-byte aligned",
            wgpu::COPY_BUFFER_ALIGNMENT
        ));
        return Vec::new();
    }
    let Some(byte_size) = element_size.checked_mul(u64::from(count)) else {
        set_error("read_buffer byte size overflows u64");
        return Vec::new();
    };
    let Some(copy_size) = align_up_u64(byte_size, wgpu::COPY_BUFFER_ALIGNMENT) else {
        set_error("read_buffer aligned byte size overflows u64");
        return Vec::new();
    };
    let parts = with_tables(|tables| {
        let Some(state) = tables.devices.get(&device_id) else {
            tables.error = format!("invalid device handle {device_id}");
            return None;
        };
        let Some(buffer) = tables.buffers.get(&buffer_id) else {
            tables.error = format!("invalid buffer handle {buffer_id}");
            return None;
        };
        Some((
            state.device.clone(),
            state.queue.clone(),
            buffer.clone(),
            buffer.size(),
        ))
    });
    let Some((device, queue, source, capacity)) = parts else {
        return Vec::new();
    };
    let end = offset.saturating_add(copy_size);
    if end > capacity {
        set_error(format!(
            "read_buffer overruns buffer {buffer_id}: copy end {end} exceeds capacity {capacity}"
        ));
        return Vec::new();
    }
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("lust-buffer-readback"),
        size: copy_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lust-buffer-readback-encoder"),
    });
    encoder.copy_buffer_to_buffer(&source, offset, &staging, 0, copy_size);
    queue.submit([encoder.finish()]);
    if let Err(error) = wait_for_buffer_map(&staging, &device).await {
        set_error(error);
        return Vec::new();
    }
    let values = {
        let view = staging.get_mapped_range(..);
        let bytes = &view[..byte_size as usize];
        let mut values = Vec::with_capacity(count as usize);
        for chunk in bytes.chunks_exact(element_size as usize) {
            values.push(bytemuck::pod_read_unaligned(chunk));
        }
        values
    };
    staging.unmap();
    clear_error();
    values
}

async fn readback_window_async_impl(
    device_id: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> u64 {
    let copy = match encode_readback_copy(device_id, x, y, width, height) {
        Ok(copy) => copy,
        Err(error) => {
            set_error(error);
            return 0;
        }
    };
    if let Err(error) = wait_for_buffer_map(&copy.buffer, &copy.device).await {
        set_error(error);
        return 0;
    }
    let hash = {
        let view = copy.buffer.get_mapped_range(..);
        checksum_mapped_copy_window(&copy, &view, x, y, width, height)
    };
    copy.buffer.unmap();
    match hash {
        Ok(hash) => {
            clear_error();
            hash
        }
        Err(error) => {
            set_error(error);
            0
        }
    }
}

fn device_dimensions(device_id: u32) -> Option<(u32, u32)> {
    with_tables(|tables| {
        tables
            .devices
            .get(&device_id)
            .map(|state| (state.width, state.height))
    })
}

/// Asynchronous FNV-1a checksum of the entire headless/offscreen target. This
/// is the browser-verifiable rendering oracle: it proves bytes produced by
/// the GPU without depending on headless Chromium's canvas compositor.
pub async fn readback_checksum_async(device_id: u32) -> u64 {
    let Some((width, height)) = device_dimensions(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    readback_window_async_impl(device_id, 0, 0, width, height).await
}

/// Asynchronous checksum of one pixel rectangle. Comparing two windows is a
/// strong rendering oracle: a uniform clear produces equal hashes while real
/// scene geometry makes them differ.
pub async fn readback_checksum_window_async(
    device_id: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> u64 {
    readback_window_async_impl(device_id, x, y, width, height).await
}

#[cfg(not(target_arch = "wasm32"))]
fn readback_window_sync_impl(device_id: u32, x: u32, y: u32, width: u32, height: u32) -> u64 {
    let copy = match encode_readback_copy(device_id, x, y, width, height) {
        Ok(copy) => copy,
        Err(error) => {
            set_error(error);
            return 0;
        }
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    copy.buffer
        .map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
    loop {
        if let Err(error) = copy.device.poll(wgpu::PollType::Wait) {
            set_error(format!("device poll failed: {error}"));
            return 0;
        }
        match receiver.try_recv() {
            Ok(Ok(())) => break,
            Ok(Err(error)) => {
                set_error(format!("readback map failed: {error}"));
                return 0;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                set_error("readback map callback disconnected before completion");
                return 0;
            }
        }
    }
    let hash = {
        let view = copy.buffer.get_mapped_range(..);
        checksum_mapped_copy_window(&copy, &view, x, y, width, height)
    };
    copy.buffer.unmap();
    match hash {
        Ok(hash) => {
            clear_error();
            hash
        }
        Err(error) => {
            set_error(error);
            0
        }
    }
}

/// Synchronous checksum of one pixel rectangle for native headless devices.
/// Browser surfaces intentionally use the asynchronous version because the
/// WebGPU event loop owns buffer mapping callbacks.
pub fn readback_checksum_window(device_id: u32, x: u32, y: u32, width: u32, height: u32) -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (device_id, x, y, width, height);
        set_error("readback_checksum_window is only available for native headless devices");
        0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        readback_window_sync_impl(device_id, x, y, width, height)
    }
}

/// FNV-1a checksum of the full native headless target.
pub fn readback_checksum(device_id: u32) -> u64 {
    let Some((width, height)) = device_dimensions(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    readback_checksum_window(device_id, 0, 0, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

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
                1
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
            )
        );
    }
}
