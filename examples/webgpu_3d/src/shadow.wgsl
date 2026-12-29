// Depth-only shadow pass: the cube geometry rendered from the sun's point of
// view. No fragment stage — the pipeline is created with color-format none,
// so only clip position matters.

struct Uniforms {
  view_proj: mat4x4<f32>,
  sun_view_proj: mat4x4<f32>,
  light_dir: vec4<f32>,
  params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VertexIn {
  @location(0) pos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) inst_offset: vec3<f32>,
  @location(4) inst_scale: f32,
  @location(5) inst_color: vec3<f32>,
  @location(6) inst_spin: f32,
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
fn vs_main(in: VertexIn) -> @builtin(position) vec4<f32> {
  let world_pos = rotate_yx(in.pos * in.inst_scale, in.inst_spin) + in.inst_offset;
  return u.sun_view_proj * vec4<f32>(world_pos, 1.0);
}
