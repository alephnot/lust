use super::*;

pub(super) fn frame_begin_impl(
    device_id: u32,
    offscreen: bool,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
) -> u32 {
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
    let Some((_device, surface_texture, view)) = frame_parts else {
        if last_error().is_empty() {
            set_error(format!("invalid device handle {device_id}"));
        }
        return 0;
    };
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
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
    let Some((_device, color_view, resolve_view, depth)) = parts else {
        set_error(format!(
            "invalid device/target/resolve/depth handles ({device_id}, {color_texture_id}, {resolve_texture_id}, {depth_texture_id})"
        ));
        return 0;
    };
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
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

/// Begin a depth-only render pass into `depth_texture_id` — no color
/// attachment at all. This is the shadow-map pass shape: geometry writes
/// depth from the light's point of view through pipelines created with
/// `color_format_code` 4 (no fragment stage), and a later lighting pass
/// samples the texture with a comparison sampler.
pub fn frame_begin_depth_target(
    device_id: u32,
    depth_texture_id: u32,
    clear_depth: f32,
    load_existing: bool,
) -> u32 {
    let parts = with_tables(|tables| {
        let device = tables.devices.get(&device_id)?.device.clone();
        let tex = tables.textures.get(&depth_texture_id)?;
        Some((device, tex.view.clone(), tex.has_stencil))
    });
    let Some((_device, depth_view, has_stencil)) = parts else {
        set_error(format!(
            "invalid device/depth handles ({device_id}, {depth_texture_id})"
        ));
        return 0;
    };
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let depth_stencil_attachment = Some(wgpu::RenderPassDepthStencilAttachment {
        view: &depth_view,
        depth_ops: Some(wgpu::Operations {
            load: if load_existing {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(clear_depth)
            },
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: has_stencil.then_some(wgpu::Operations {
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
            label: Some("lust-depth-render-pass"),
            color_attachments: &[],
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
                _view: depth_view,
            },
        );
        handle
    })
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
    let Some((_device, surface_texture, msaa_view, resolve_view, depth)) = parts else {
        if last_error().is_empty() {
            set_error(format!(
                "invalid device/msaa/depth handles ({device_id}, {msaa_texture_id}, {depth_texture_id})"
            ));
        }
        return 0;
    };
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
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

pub(super) fn with_frame_pass<R>(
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
    if let Some(texture) = frame.surface_texture {
        // Present requires the batch on the GPU timeline first: finish and
        // submit the whole frame's accumulated work, then present.
        queue.submit([encoder.finish()]);
        texture.present();
    } else {
        // Offscreen and intermediate passes never submit: the encoder goes
        // back to the device so the next pass keeps recording into the same
        // batch. The batch reaches the GPU at the next flush point — surface
        // present, readback, explicit device_flush, or an ordering-sensitive
        // queue write.
        with_tables(|tables| park_batch_encoder(tables, frame.device_id, encoder));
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
    let Some((_device, _, _)) = device_parts(device_id) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        set_error(format!("invalid device handle {device_id}"));
        return 0;
    };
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

pub(super) fn with_compute_pass<R>(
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

/// Issue an indirect compute dispatch using workgroup counts stored in
/// `buffer_id` at `offset` — three `u32`s written by the CPU or, in the
/// GPU-driven pattern, by an earlier compute pass in the same submission.
pub fn compute_dispatch_indirect(pass_id: u32, buffer_id: u32, offset: u64) -> bool {
    let Some(buffer) = with_tables(|tables| tables.buffers.get(&buffer_id).cloned()) else {
        set_error(format!("invalid buffer handle {buffer_id}"));
        return false;
    };
    let ok = with_compute_pass(pass_id, |pass| {
        pass.dispatch_workgroups_indirect(&buffer, offset);
    })
    .is_some();
    if !ok {
        set_error(format!("invalid or closed compute pass handle {pass_id}"));
    }
    ok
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
    let Some((device, _queue)) = device_queue else {
        set_error(format!("invalid device handle {}", compute.device_id));
        return false;
    };
    drop(compute.pass);
    let Some(encoder) = compute.encoder else {
        set_error("compute encoder was already consumed");
        return false;
    };
    // Compute passes join the frame batch exactly like offscreen render
    // passes: park the encoder, submit at the next flush point. The classic
    // GPU-driven pattern — compute writing indirect arguments consumed by a
    // later render pass — now lands in one submission with correct ordering.
    with_tables(|tables| park_batch_encoder(tables, compute.device_id, encoder));
    let _ = device.poll(wgpu::PollType::Poll);
    clear_error();
    true
}

pub(super) struct ReadbackCopy {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
}

pub(super) fn validate_readback_window(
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

pub(super) fn encode_readback_copy(
    device_id: u32,
    x: u32,
    y: u32,
    req_width: u32,
    req_height: u32,
) -> Result<ReadbackCopy, String> {
    let Some((device, _queue, texture, width, height)) = with_tables(|tables| {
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
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        return Err(format!("invalid device handle {device_id}"));
    };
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
    with_tables(|tables| park_batch_encoder(tables, device_id, encoder));
    // The caller maps immediately after, so the batch must reach the GPU now.
    // This is the one submission a readback frame was always going to cost.
    device_flush(device_id);
    Ok(ReadbackCopy {
        device,
        buffer,
        width,
        height,
        padded_bytes_per_row: padded,
    })
}

pub(super) fn checksum_mapped_copy_window(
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
pub(super) struct MapCallbackState {
    result: Option<Result<(), String>>,
    waker: Option<std::task::Waker>,
}

pub(super) fn lock_map_callback_state(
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
            // One maintain pass is enough on wasm: WebGL2 instances run with
            // GlFenceBehavior::AutoFinish so submissions report complete at
            // submit time, and WebGPU resolves map_async through a JS promise
            // microtask that wakes the registered waker independently.
            let _ = device.poll(wgpu::PollType::Poll);
            if let Some(result) = lock_map_callback_state(&state).result.take() {
                return std::task::Poll::Ready(result);
            }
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
    let Some((device, _queue, source, capacity)) = parts else {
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
    let Some(mut encoder) = with_tables(|tables| take_batch_encoder(tables, device_id)) else {
        set_error(format!("invalid device handle {device_id}"));
        return Vec::new();
    };
    encoder.copy_buffer_to_buffer(&source, offset, &staging, 0, copy_size);
    with_tables(|tables| park_batch_encoder(tables, device_id, encoder));
    // Mapping requires the copy on the GPU timeline: flush the batch first.
    device_flush(device_id);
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

pub(super) fn device_dimensions(device_id: u32) -> Option<(u32, u32)> {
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
pub(super) fn readback_window_sync_impl(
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

/// Dump the full native headless target as a deterministic RGBA8 PNG file at
/// `path`. Returns `false` with `last_error()` populated on failure or on wasm.
pub fn readback_save_png(device_id: u32, path: &str) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (device_id, path);
        set_error("readback_save_png is only available for native headless devices");
        false
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some((width, height)) = device_dimensions(device_id) else {
            set_error(format!("invalid device handle {device_id}"));
            return false;
        };
        let copy = match encode_readback_copy(device_id, 0, 0, width, height) {
            Ok(copy) => copy,
            Err(error) => {
                set_error(error);
                return false;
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
                return false;
            }
            match receiver.try_recv() {
                Ok(Ok(())) => break,
                Ok(Err(error)) => {
                    set_error(format!("readback map failed: {error}"));
                    return false;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    set_error("readback map callback disconnected before completion");
                    return false;
                }
            }
        }
        let rgba = {
            let view = copy.buffer.get_mapped_range(..);
            let row_bytes = copy.width as usize * 4;
            let padded = copy.padded_bytes_per_row as usize;
            let mut out = Vec::with_capacity(row_bytes * copy.height as usize);
            for row in 0..copy.height as usize {
                let start = row * padded;
                out.extend_from_slice(&view[start..start + row_bytes]);
            }
            out
        };
        copy.buffer.unmap();
        let png = match encode_png_rgba8(width, height, &rgba) {
            Ok(bytes) => bytes,
            Err(error) => {
                set_error(error);
                return false;
            }
        };
        if let Err(error) = std::fs::write(path, png) {
            set_error(format!("readback_save_png write '{path}': {error}"));
            return false;
        }
        clear_error();
        true
    }
}
