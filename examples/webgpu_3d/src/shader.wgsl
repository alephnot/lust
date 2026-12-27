struct Uniforms {
  view_proj: mat4x4<f32>,
  light_dir: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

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
  return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
  let n = normalize(in.normal);
  let l = normalize(u.light_dir.xyz);
  let ndl = max(dot(n, l), 0.22);
  let albedo = textureSample(tex, samp, in.uv).rgb * in.color;
  return vec4<f32>(albedo * ndl, 1.0);
}
