# For nsh's issue tracker (not filed)

Two reports, one fix each, as nsh's CONTRIBUTING asks. Both were found on
0.8.0 and still apply to 0.10.0 (138a434, 2026-12-16).

## 1. windows: shaders render on another GPU than the window's

**Title:** `windows: Open the shader device on the window's adapter`

**What happens.** On a machine with two GPUs, shader views render on one
and the window draws on the other, so no frame can stay on the GPU:
`OpenSharedFence` fails with `E_INVALIDARG` and every frame is read back
and uploaded again (`shader: cannot open a shared frame (The parameter is
incorrect. (0x80070057)); reading frames back`).

- The window: `gfx.rs` `create_d3d` calls `D3D11CreateDevice(None, …)`, the
  default adapter (the first DXGI enumerates).
- The shaders: `nsh-engine` `shader.rs` `Renderer::new` asks wgpu for
  `PowerPreference::LowPower`, which sorts integrated adapters first.

They differ on a desktop whose monitor is on a graphics card while the
CPU's integrated GPU is enabled (every Ryzen 7000/9000 has one). Not
tested, but the same follows on a laptop once the user gives the app "High
performance" in Settings > System > Display > Graphics: that setting
reorders DXGI's adapters, so the window moves and the shaders do not.
`shader_surfaces_windows.rs` already says "The renderer must be on
Direct3D 12, on the backend's adapter"; nothing makes it so.

**Measured** (Windows 11 26100, RTX 4090 with the monitor + Ryzen 7 7800X3D
Radeon, wgpu 29.0.4, one full-window `shader()` view at rest; 0.8.0 here
has fix 2 below, without which the view is blank; the last two columns are
the process's dedicated GPU memory, from the `GPU Process Memory`
counters):

| | shaders' adapter | shared texture | on the Radeon | on the 4090 |
|---|---|---|---|---|
| 0.8.0 | Radeon | fails, read back | 16 MB | 25 MB |
| 0.8.0, Graphics: High performance | Radeon | fails, read back | 16 MB | 25 MB |
| 0.8.0, Graphics: Power saving | Radeon | opens (the window moved to it) | 42 MB | 19 MB |
| patched | RTX 4090 | opens | 0 | 62 MB |
| patched, Graphics: High performance | RTX 4090 | opens | 0 | 62 MB |
| patched, Graphics: Power saving | Radeon, with the window | opens | 42 MB | 19 MB |

**Fix** (about 120 lines with their comments, Windows only; other
platforms call `Renderer::new` as before):

- `nsh-engine`: `shader::AdapterLuid { low, high }` and
  `Renderer::on_adapter(format, adapter)`. On the first entry of
  `backend_order()` (Direct3D 12 alone) it takes, from
  `instance.enumerate_adapters(Backends::DX12)`, the adapter whose
  `GetDesc1().AdapterLuid` matches; where there is none (a GPU without
  Direct3D 12, which wgpu also leaves out for Haswell) it asks for the
  low-power one, as `new` does. `takes()` still sends a software adapter to
  the last entry. `shader_off.rs` gets the same function.
- `nsh-platform-windows`: `gfx::adapter()` reads the LUID from the Direct3D
  11 device (`IDXGIDevice::GetAdapter`, `GetDesc`), and
  `Surface::shader_renderer` opens the device with
  `Renderer::open_on_adapter` (0.9 opens it off the UI thread; the LUID is
  read on it first).

That two-crate form is in this repository's history (0.9.0, commit
`ed119f8`). Since 0.10 the CLI refuses an app that patches
nsh-platform-windows, so `.patches/nsh-engine` now carries a nsh-engine-only
form: on the Direct3D 12 entry, the adapter whose LUID is DXGI's default
adapter's (`EnumAdapters1(0)`), which is the one `D3D11CreateDevice(None, …)`
picks (`src/{shader,shader_surfaces_windows}.rs` against 0.10.0). Upstream
should still take the LUID from the backend's device, which also covers a
WARP fallback.

**Not done here.**

- No test. One that fits: for each hardware adapter Direct3D 12 lists,
  `Renderer::on_adapter` gives a renderer whose `adapter_luid()` (already
  there for tests) is that adapter's.
- `gpu::open_device` asks for `PowerPreference::HighPerformance`. GPU views
  draw nothing on Windows yet, but `GpuViews::surface` already hands out the
  same shared textures: once the backend shows them, a laptop whose window
  is on the integrated GPU has this bug the other way round. It should take
  the same adapter.
- A device lost and made again on another adapter leaves the renderer where
  it was (frames are read back from then on, as today).

A smaller change with the same result here, without the LUID: on Windows
ask for `PowerPreference::None` on the Direct3D 12 entry. wgpu then takes
the first adapter of `EnumAdapters1`, which is the one
`D3D11CreateDevice(None, …)` uses. It holds only while the backend keeps
making its device on the default adapter.

## 2. windows: a shader view in an app window stays blank when its shared texture cannot be opened

**Title:** `windows: Read a shader view's frames back in app windows too when its texture cannot be opened`

**What happens.** When `open` fails (the case above, a driver without
shared fences, another adapter after a device loss), `ShaderState::bitmap`
queues the view in `UNSHARED` and `shader::reveal` sends it back to reading
its frames. Only `render::frame` calls `reveal`. A window made with
`desktop::window` draws through `render::window_frame`, which never does:
the view stays queued and draws nothing. Seen on the machine above: a
`shader()` view in the main window of a Rust app was blank.

**Fix.** `crate::shader::reveal();` at the top of `render::window_frame`,
as `render::frame` has (`.patches/nsh-platform-windows/src/render.rs`).
