struct Uniforms {
  data: vec4<f32>, // x = world-units-per-half-width aspect, y = elapsed seconds
};

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;
@group(0) @binding(1)
var sprite_texture: texture_2d<f32>;
@group(0) @binding(2)
var sprite_sampler: sampler;

struct VertexInput {
  @location(0) corner: vec2<f32>,
  @location(1) center: vec2<f32>,
  @location(2) size: vec2<f32>,
  @location(3) color: vec4<f32>,
  @location(4) rotation: f32,
};

struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) color: vec4<f32>,
  @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
  let aspect = max(uniforms.data.x, 0.001);
  let c = cos(input.rotation);
  let s = sin(input.rotation);
  let local = input.corner * input.size;
  let rotated = vec2<f32>(
    local.x * c - local.y * s,
    local.x * s + local.y * c
  );
  let world = input.center + rotated;

  var output: VertexOutput;
  output.position = vec4<f32>(world.x / aspect, world.y, 0.0, 1.0);
  output.color = input.color;
  output.uv = input.corner + vec2<f32>(0.5, 0.5);
  return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
  // A very subtle luminance pulse makes the scene feel alive without
  // hiding state in the shader; time arrives explicitly through the uniform.
  let pulse = 0.96 + 0.04 * sin(uniforms.data.y * 3.0);
  let texel = textureSample(sprite_texture, sprite_sampler, input.uv);
  return vec4<f32>(input.color.rgb * texel.rgb * pulse, input.color.a * texel.a);
}
