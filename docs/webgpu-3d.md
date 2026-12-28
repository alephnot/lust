# lust❤️‍🔥 WebGPU 3D Guide

Lust's 3D stack pairs pure-Lust math (`std/math.lust`) and WGSL shaders
(validated at compile time by `naga` with `LST6027`) with explicit handle-based
rendering (`host/lust-wgpu` + `std/wgpu.lust`).

## Math (`std/math.lust`)

Right-handed, column-major, WebGPU `[0, 1]` depth convention:

- Vectors & scalars: `vec2`, `vec3`, `vec4`, `vec3-lerp`, `lerp`, `lerp-f32`, `clamp-f32`, `clamp01`, `clamp01-f32`, `fract`, `fract-f32`
- Quaternions: `quat-identity`, `quat-from-axis-angle`, `quat-mul`, `quat-slerp`
- Matrices: `mat4-identity`, `mat4-translation`, `mat4-scale`, `mat4-from-quat`,
  `mat4-look-at`, `mat4-perspective`, `mat4-ortho`, `mat4-mul`, `mat4-transpose`,
  `mat4-transform-vec4`, `mat4-inverse` (`(Maybe Mat4)`)

## 3D Pipeline Primitives (`std/wgpu.lust`)

- Explicit layouts: `create-bind-group-layout`, `create-pipeline-layout`,
  `create-pipeline-with-layout`, `create-compute-pipeline-with-layout`,
  `create-bind-group-explicit`
- Depth & MSAA: `create-depth-texture` (formats `1` `Depth32Float`, `2`
  `Depth24Plus`, `3` `Depth24PlusStencil8`), `create-depth-stencil-texture`,
  `create-render-target-rgba8`, `begin-target-frame`,
  `begin-target-frame-resolve`, `begin-msaa-frame`
- Dynamic pass state: `set-viewport`, `set-scissor-rect`, `set-stencil-reference`,
  `draw-indirect`, `draw-indexed-indirect`
- Textures & queries: `create-texture-rgba8-mipmapped`, `write-texture-region`,
  `copy-texture-to-texture`, `create-timestamp-query-set`, `write-timestamp`,
  `resolve-query-set` (`buffer-kind-query-resolve` = `5`)

## Examples

- `examples/webgpu_3d/` — interactive instanced 7-cube 3D showcase with
  mouse-drag + keyboard orbit camera (`Arrow`/`WASD`, `Q`/`E` zoom, `R` reset),
  explicit layouts, depth buffer, back-face culling, mipmaps, full browser
  `ResizeObserver` lifecycle (`game/resize-observe`, `game/resize-take-changed?`,
  `wgpu/resize`, `game/resize-unobserve`), Web Audio panning trigger (`Space`),
  and camera-state JSON clipboard export (`KeyC` via `std/json.lust` +
  `game/clipboard-write-text`), verified on native, `wasm32`, `lust test`, and
  headless Chromium smoke.
- `examples/desktop_game/` — headless check + guide for pairing `winit` with
  `host/lust-wgpu::init_surface` without adding `winit` to headless builds.
