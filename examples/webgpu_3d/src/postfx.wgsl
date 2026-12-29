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
// knee so the cutoff does not flicker on shimmering edges.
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

// Separable gaussian blur, one direction per entry point. Radius and weights
// are tuned for half-resolution bloom textures (texel size passed in uv space
// derived from the texture itself).
@fragment
fn fs_blur_h(in: VertexOut) -> @location(0) vec4<f32> {
  let texel = 1.0 / vec2<f32>(textureDimensions(src_tex));
  var acc = textureSample(src_tex, src_samp, in.uv).rgb * 0.227027;
  let w = vec4<f32>(0.1945946, 0.1216216, 0.054054, 0.016216);
  for (var i = 1; i <= 4; i = i + 1) {
    let off = vec2<f32>(texel.x * f32(i) * 1.5, 0.0);
    acc = acc + textureSample(src_tex, src_samp, in.uv + off).rgb * w[i - 1];
    acc = acc + textureSample(src_tex, src_samp, in.uv - off).rgb * w[i - 1];
  }
  return vec4<f32>(acc, 1.0);
}

@fragment
fn fs_blur_v(in: VertexOut) -> @location(0) vec4<f32> {
  let texel = 1.0 / vec2<f32>(textureDimensions(src_tex));
  var acc = textureSample(src_tex, src_samp, in.uv).rgb * 0.227027;
  let w = vec4<f32>(0.1945946, 0.1216216, 0.054054, 0.016216);
  for (var i = 1; i <= 4; i = i + 1) {
    let off = vec2<f32>(0.0, texel.y * f32(i) * 1.5);
    acc = acc + textureSample(src_tex, src_samp, in.uv + off).rgb * w[i - 1];
    acc = acc + textureSample(src_tex, src_samp, in.uv - off).rgb * w[i - 1];
  }
  return vec4<f32>(acc, 1.0);
}

// Composite: HDR scene + bloomed highlights, ACES-fitted tonemap, gamma.
// The composite pass uses a wider binding set than the blur passes, so it
// carries its own layout: bindings 2/3 join the hdr pair in one group.
@group(0) @binding(2) var bloom_tex: texture_2d<f32>;
@group(0) @binding(3) var bloom_samp: sampler;

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
  // Narkowicz ACES approximation.
  let a = 2.51;
  let b = 0.03;
  let c = 2.43;
  let d = 0.59;
  let e = 0.14;
  return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_composite(in: VertexOut) -> @location(0) vec4<f32> {
  let hdr = textureSample(src_tex, src_samp, in.uv).rgb;
  let bloom = textureSample(bloom_tex, bloom_samp, in.uv).rgb;
  let combined = hdr + bloom * 0.65;
  let mapped = aces_tonemap(combined);
  let gamma = pow(mapped, vec3<f32>(1.0 / 2.2));
  return vec4<f32>(gamma, 1.0);
}
