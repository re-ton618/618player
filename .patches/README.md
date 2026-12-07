# Patched crates

Two crates from crates.io, each with the lines marked `Patched (618 Player)`.
Both are in `.cargo/config.toml`'s `[patch.crates-io]`. To see what a patch
changes, compare it with the crate in the registry:
`git diff --no-index %USERPROFILE%\.cargo\registry\src\<index>\nsh-engine-0.8.0\src .patches\nsh-engine\src`.

## Shaders on the window's GPU: nsh-engine and nsh-platform-windows 0.8.0

A desktop with a graphics card and the CPU's integrated GPU both enabled
(here: an RTX 4090 the monitor is on, and a Ryzen 7800X3D's Radeon) drew
the visualizer on the Radeon and copied every frame to the 4090 through
system memory: the window's Direct3D 11 device is on the default adapter
(`gfx.rs`, `D3D11CreateDevice(None, …)`), while nsh-engine asked wgpu for
`PowerPreference::LowPower` (`shader.rs`), the integrated GPU. The texture
the two devices share cannot be opened across GPUs.

- `nsh-engine`: `shader::Renderer::on_adapter(format, AdapterLuid)`
  (Windows only) opens the shaders' device on the Direct3D 12 adapter with
  that LUID, and where Direct3D 12 has none does what `Renderer::new` does
  (`src/shader.rs`, `src/shader_surfaces_windows.rs`, `src/shader_frame.rs`;
  `src/shader_off.rs` has the same function for a build without shaders).
  `Renderer::new` picks as before, so macOS, Linux and Android are as they
  were.
- `nsh-platform-windows`: `gfx::adapter()` is the LUID of the adapter its
  Direct3D 11 device is on, and `Surface::shader_renderer` asks for the
  renderer there (`src/gfx.rs`, `src/surface.rs`).

Checked on that machine with
`RUST_LOG=nsh_engine::shader=debug,nsh_platform_windows::shader=debug`: the
log names the adapter (`shaders: AdapterInfo { name: … }`), and
`shader: cannot open a shared frame (…); reading frames back` is gone.
Windows' Settings > System > Display > Graphics moves the window's device
(Power saving: the Radeon), and the shaders now follow it.

`upstream-shader-adapter.md` is the text for nsh's issue tracker.

## Shader views in app windows: nsh-platform-windows 0.8.0

One line added: `crate::shader::reveal();` at the top of
`render::window_frame` (`src/render.rs`), as `render::frame` already has.

Why: a shader view first draws on a texture shared between Direct3D 12 and
Direct3D 11. Where that texture cannot be opened, the view is queued to go
back to reading its frames back, and `reveal` does that before the next
frame. It cannot be opened when the two devices are on different GPUs
(`OpenSharedFence` fails with `E_INVALIDARG`), which the patch above ends on
a machine whose window GPU has Direct3D 12; it still happens where that GPU
has none (the shaders then open on another one), after a device loss that
moves the window to another adapter, and with a driver without shared
fences.

Only `render::frame` called `reveal`; windows made with `desktop::window`
(618 Player's main window) draw through `window_frame`, so the view stayed
queued and drew nothing, forever.

## Where the patches are applied

`.cargo/config.toml`'s `[patch.crates-io]`, not `Cargo.toml`'s: nsh builds
in a generated workspace (`.nsh/rust`) that ignores the app's own `[patch]`
tables, so with a patch in `Cargo.toml` only plain `cargo` builds had the
fix, and `nsh package` (the releases) did not. Check that a build used them:
`nsh package -v` prints
`Compiling nsh-engine v0.8.0 (…\.patches\nsh-engine)` and
`Compiling nsh-platform-windows v0.8.0 (…\.patches\nsh-platform-windows)`;
without the path, the crates.io copy was built. The patched `nsh-engine` is
built for every target, Android's too; `nsh-platform-windows` for Windows
alone.

Remove an entry in `.cargo/config.toml` and its folder once an nsh release
has the fix.

## Why the folder's name starts with a dot

`nsh package` decides whether the runner links WebKitGTK (Linux) and
WebView2 (Windows) by searching every `.rs` file under the app's crate for
`WebView` or `web_view`, skipping `target` and folders whose names start
with a dot. These crates are full of both, so as `patches/` every package
linked a web view the app never makes: on Linux, a WebKitGTK the user had to
install for nothing. Keep any vendored Rust source in a dot folder, and
`WebView` out of `src/`'s code and comments.
