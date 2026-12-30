// Post-processing passes for the HDR pipeline, all drawn as fullscreen
// triangles with no vertex buffers: the vertex shader synthesizes positions
// from the vertex index.

struct VertexOut {
  @builtin(position) clip_pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> VertexOut {
  var out: VertexOut;
  // Single triangle covering the screen: (-1,-1), (3,-1), (-1,3).
  let x = f32((idx << 1u) & 2u);
  let y = f32(idx & 2u);
  out.clip_pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
  out.uv = vec2<f32>(x, y);
  return out;
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;

// Bright-pass: keep only radiance above the bloom threshold, with a soft
// knee so the cutoff does not flicker on shimmering edges. Doubles as the
// first downsample: it renders straight into the half-resolution chain root.
@fragment
fn fs_brightpass(in: VertexOut) -> @location(0) vec4<f32> {
  let c = textureSample(src_tex, src_samp, in.uv).rgb;
  let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
  let threshold = 1.3;
  let knee = 0.5;
  let soft = clamp(luma - threshold + knee, 0.0, 2.0 * knee);
  let weight = max(soft * soft / (4.0 * knee), luma - threshold) / max(luma, 1e-4);
  return vec4<f32>(c * max(weight, 0.0), 1.0);
}

// Downsample one mip level: a four-tap box in the source texel space. The
// pyramid structure is what spreads the bloom — each level doubles the
// effective radius at half the cost, which is how mip-chain bloom buys its
// wide halo without the separable-blur iteration cost.
@fragment
fn fs_downsample(in: VertexOut) -> @location(0) vec4<f32> {
  let texel = 1.0 / vec2<f32>(textureDimensions(src_tex));
  var acc = textureSample(src_tex, src_samp, in.uv).rgb * 0.5;
  acc = acc + textureSample(src_tex, src_samp, in.uv + vec2<f32>(texel.x, 0.0)).rgb * 0.125;
  acc = acc + textureSample(src_tex, src_samp, in.uv - vec2<f32>(texel.x, 0.0)).rgb * 0.125;
  acc = acc + textureSample(src_tex, src_samp, in.uv + vec2<f32>(0.0, texel.y)).rgb * 0.125;
  acc = acc + textureSample(src_tex, src_samp, in.uv - vec2<f32>(0.0, texel.y)).rgb * 0.125;
  return vec4<f32>(acc, 1.0);
}

@group(0) @binding(2) var base_tex: texture_2d<f32>;
@group(0) @binding(3) var base_samp: sampler;

// Upsample the smaller mip and add it onto this level's own radiance. The
// addition happens in-shader rather than through blend state so the pass
// stays a plain overwrite — no read-write aliasing hazards, no alpha-channel
// semantics to get wrong.
@fragment
fn fs_upsample_add(in: VertexOut) -> @location(0) vec4<f32> {
  let low = textureSample(src_tex, src_samp, in.uv).rgb;
  let base = textureSample(base_tex, base_samp, in.uv).rgb;
  // Weighting the upsampled energy slightly below 1.0 keeps the halo from
  // overpowering the core as the pyramid widens.
  return vec4<f32>(base + low * 0.85, 1.0);
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
  // Narkowicz ACES approximation.
  let a = 2.51;
  let b = 0.03;
  let c = 2.43;
  let d = 0.59;
  let e = 0.14;
  return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

struct CompositeUniforms {
  view_proj: mat4x4<f32>,
  sun_view_proj: mat4x4<f32>,
  light_dir: vec4<f32>,
  params: vec4<f32>,  // w: 1.0 when the surface/headless target is sRGB
  camera_pos: vec4<f32>,
  postfx: vec4<f32>,  // x: exposure, y: bloom strength, zw unused
};

@group(0) @binding(4) var<uniform> cu: CompositeUniforms;

@fragment
fn fs_composite(in: VertexOut) -> @location(0) vec4<f32> {
  let hdr = textureSample(src_tex, src_samp, in.uv).rgb;
  let bloom = textureSample(base_tex, base_samp, in.uv).rgb;
  // params.x exposure scales the HDR input ahead of the tonemap; params.y
  // is bloom strength. Both live in the shared scene uniform buffer so the
  // host can art-direct without recompiling shaders.
  let exposed = hdr * cu.postfx.x;
  let combined = exposed + bloom * cu.postfx.y;
  let mapped = aces_tonemap(combined);
  // sRGB targets encode linear->sRGB in hardware on write; applying pow here
  // as well double-converts and lifts every midtone. Non-sRGB targets (the
  // WebGL2 fallback blit) need the manual encode instead.
  let manual = pow(mapped, vec3<f32>(1.0 / 2.2));
  let encoded = mix(manual, mapped, vec3<f32>(cu.params.w));
  return vec4<f32>(encoded, 1.0);
}
