// Main scene pass: Lambert shading + shadow-mapped sun + emissive highlights,
// rendered into the rgba16float HDR target so emissive values above 1.0 carry
// real radiance into the bloom chain.

struct Uniforms {
  view_proj: mat4x4<f32>,
  sun_view_proj: mat4x4<f32>,
  light_dir: vec4<f32>,
  params: vec4<f32>,  // x: shadow bias, y: shadow map texel size, z: shadow strength, w: unused
  camera_pos: vec4<f32>,
  postfx: vec4<f32>,  // x: exposure, y: bloom strength, zw unused
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var shadow_map: texture_depth_2d;
@group(0) @binding(4) var shadow_samp: sampler_comparison;

struct VertexIn {
  @location(0) pos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) inst_offset: vec3<f32>,
  @location(4) inst_scale: f32,
  @location(5) inst_color: vec3<f32>,
  @location(6) inst_spin: f32,
};

struct VertexOut {
  @builtin(position) clip_pos: vec4<f32>,
  @location(0) normal: vec3<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) color: vec3<f32>,
  @location(3) world_pos: vec3<f32>,
};

fn rotate_yx(v: vec3<f32>, angle: f32) -> vec3<f32> {
  let cy = cos(angle);
  let sy = sin(angle);
  let ry = vec3<f32>(v.x * cy + v.z * sy, v.y, -v.x * sy + v.z * cy);
  let cx = cos(angle * 0.45);
  let sx = sin(angle * 0.45);
  return vec3<f32>(ry.x, ry.y * cx - ry.z * sx, ry.y * sx + ry.z * cx);
}

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
  var out: VertexOut;
  let world_pos = rotate_yx(in.pos * in.inst_scale, in.inst_spin) + in.inst_offset;
  out.clip_pos = u.view_proj * vec4<f32>(world_pos, 1.0);
  out.normal = rotate_yx(in.normal, in.inst_spin);
  out.uv = in.uv;
  out.color = in.inst_color;
  out.world_pos = world_pos;
  return out;
}

fn interleaved_gradient_noise(p: vec2<f32>) -> f32 {
  return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Spiral-ish 12-tap disk, radius in unit-texel space before scaling.
fn poisson12(i: i32) -> vec2<f32> {
  let fi = f32(i);
  let r = 0.35 + 0.65 * sqrt((fi + 0.5) / 12.0);
  let a = fi * 2.3999632;  // golden angle: maximally uniform coverage
  return vec2<f32>(cos(a), sin(a)) * r;
}

fn shadow_visibility(world_pos: vec3<f32>, ndl: f32, in_world_xy: vec2<f32>) -> f32 {
  // Project into sun clip space, then to depth-texture uv. Clip-space y is
  // inverted relative to texture rows.
  let lp = u.sun_view_proj * vec4<f32>(world_pos, 1.0);
  let proj = lp.xyz / lp.w;
  let uv = vec2<f32>(proj.x * 0.5 + 0.5, proj.y * -0.5 + 0.5);
  if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || proj.z > 1.0 {
    return 1.0;
  }
  // Slope-scaled bias: grazing angles need more slack than direct hits.
  let bias = u.params.x * (1.0 + 2.0 * (1.0 - ndl));
  let depth = proj.z - bias;
  // Rotated poisson-disk PCF: twelve taps in a spiral pattern, rotated per
  // pixel by noise-free interleaved gradient noise. The rotation trades the
  // rigid grid aliasing of a fixed kernel for high-frequency variation that
  // the eye reads as softness, and the spiral radius is wide enough for
  // genuinely penumbral edges rather than a sharpened hard shadow.
  let noise = interleaved_gradient_noise(in_world_xy);
  let angle = noise * 6.2831853;
  let rot = mat2x2<f32>(
    vec2<f32>(cos(angle), -sin(angle)),
    vec2<f32>(sin(angle), cos(angle)),
  );
  var sum = 0.0;
  for (var i = 0; i < 12; i = i + 1) {
    let tap = poisson12(i) * u.params.y * 2.2;
    let offset = rot * tap;
    sum = sum + textureSampleCompare(shadow_map, shadow_samp, uv + offset, depth);
  }
  return sum / 12.0;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
  let n = normalize(in.normal);
  let l = normalize(u.light_dir.xyz);
  let ndl = max(dot(n, l), 0.0);
  let albedo = textureSample(tex, samp, in.uv).rgb * in.color;
  // Noise seed from world position: stable on surfaces as the camera moves,
  // avoiding the shadow-edge shimmer a screen-space seed would produce.
  let shadow = shadow_visibility(in.world_pos, ndl, in.world_pos.xy * 37.0);
  let lit = mix(1.0, shadow, u.params.z);
  // Ambient floor keeps shadowed faces readable; direct term is shadowed.
  // Values stay linear HDR — instances colored above 1.0 radiate real
  // overbright signal for the bloom chain to find.
  // Blinn-Phong specular — the highlight rides the same shadow visibility as
  // the diffuse term (a shadowed surface shows no sun glint), and it is
  // intentionally strong enough on sun-facing faces to cross into HDR,
  // feeding the bloom chain small hot sparkle sources alongside the emitter.
  let v = normalize(u.camera_pos.xyz - in.world_pos);
  let h = normalize(v + l);
  let spec = pow(max(dot(n, h), 0.0), 42.0) * ndl * lit;
  let diffuse = albedo * (0.13 + ndl * lit);
  return vec4<f32>(diffuse + vec3<f32>(1.35, 1.25, 1.1) * spec, 1.0);
}
