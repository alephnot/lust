use super::*;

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

/// Create an RGBA16-float HDR render-to-texture color target. Unlike
/// [`create_render_target_rgba8`] (which follows the device surface format so
/// default pipelines can draw into it), this target is explicitly
/// `Rgba16Float`; pipelines must be built with `color_format_code` 3 to match.
/// Linear values above 1.0 survive the render, which is what makes real HDR
/// bloom extraction possible.
pub fn create_render_target_rgba16float(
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
        label: Some("lust-hdr-render-target"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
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
    color_format_code: u32,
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
    // Color target format: 0 = device surface format (default), 1 = Rgba8Unorm,
    // 2 = Rgba8UnormSrgb, 3 = Rgba16Float (HDR), 4 = no color target at all
    // (depth-only passes such as shadow-map rendering). Any other value is
    // rejected so layout mistakes surface as host errors rather than wgpu
    // validation panics.
    let color_format = match color_format_code {
        0 => Some(format),
        1 => Some(wgpu::TextureFormat::Rgba8Unorm),
        2 => Some(wgpu::TextureFormat::Rgba8UnormSrgb),
        3 => Some(wgpu::TextureFormat::Rgba16Float),
        4 => None,
        other => {
            set_error(format!("unknown color target format {other}"));
            return 0;
        }
    };
    let targets: Vec<Option<wgpu::ColorTargetState>> = color_format
        .map(|fmt| {
            Some(wgpu::ColorTargetState {
                format: fmt,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })
        })
        .into_iter()
        .collect();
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
        fragment: if targets.is_empty() {
            None
        } else {
            Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fs_entry),
                compilation_options: Default::default(),
                targets: &targets,
            })
        },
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
        0,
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

/// Create a bind group against an explicit layout handle.
pub fn create_bind_group_explicit(device_id: u32, layout_id: u32, entries: &[u32]) -> u32 {
    let Some(layout) = with_tables(|tables| tables.bind_group_layouts.get(&layout_id).cloned())
    else {
        set_error(format!("invalid bind group layout handle {layout_id}"));
        return 0;
    };
    create_bind_group_with_layout(device_id, layout, entries)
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
