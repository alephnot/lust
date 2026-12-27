# Desktop Game Runner (`examples/desktop_game`)

Demonstrates running the exact same `std/math.lust`, `std/wgpu.lust`, and
`std/game.lust` code natively without forcing `winit` into the headless
`host/lust-wgpu` crate.

## Pairing with `winit`

`host/lust-wgpu` exposes:

```rust
pub async fn init_surface(
    target: impl Into<wgpu::SurfaceTarget<'static>>,
    width: u32,
    height: u32,
) -> u32
```

In a desktop crate depending on `winit` and `lust-wgpu-host`, pass an
`Arc<winit::window::Window>` to `init_surface`, forward `WindowEvent::Resized`
to `resize_device`, and drive the exact same `std/wgpu.lust` frame loop.
`winit` is intentionally kept out of `host/lust-wgpu/Cargo.toml` so headless
CI and wasm32 builds remain lean and offline-friendly.
