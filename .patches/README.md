# Patched crates

Three crates from crates.io, each with the lines marked `Patched (618 Player)`.
All are in `.cargo/config.toml`'s `[patch.crates-io]`. To see what a patch
changes, compare it with the crate in the registry:
`git diff --no-index %USERPROFILE%\.cargo\registry\src\<index>\nsh-engine-0.9.0\src .patches\nsh-engine\src`.

## Shaders on the window's GPU: nsh-engine and nsh-platform-windows 0.9.0

A desktop with a graphics card and the CPU's integrated GPU both enabled
(here: an RTX 4090 the monitor is on, and a Ryzen 7800X3D's Radeon) drew
the visualizer on the Radeon and copied every frame to the 4090 through
system memory: the window's Direct3D 11 device is on the default adapter
(`gfx.rs`, `D3D11CreateDevice(None, …)`), while nsh-engine asked wgpu for
`PowerPreference::LowPower` (`shader.rs`), the integrated GPU. The texture
the two devices share cannot be opened across GPUs.

- `nsh-engine`: `shader::Renderer::on_adapter(format, AdapterLuid)`
  (Windows only) opens the shaders' device on the Direct3D 12 adapter with
  that LUID, and where Direct3D 12 has none does what `Renderer::new` does;
  `Renderer::open_on_adapter` does it on a thread of its own, as
  `Renderer::open` does `new` (`src/shader.rs`,
  `src/shader_surfaces_windows.rs`, `src/shader_frame.rs`;
  `src/shader_off.rs` has the same functions for a build without shaders).
  `Renderer::new` picks as before, so macOS, Linux and Android are as they
  were.
- `nsh-platform-windows`: `gfx::adapter()` is the LUID of the adapter its
  Direct3D 11 device is on, and `Surface::shader_renderer` opens the
  renderer there (`src/gfx.rs`, `src/surface.rs`). Since 0.9 the device
  opens off the UI thread; the LUID is still read on it, where the Direct3D
  11 device lives.

Checked on that machine with
`RUST_LOG=nsh_engine::shader=debug,nsh_platform_windows::shader=debug`: the
log names the adapter (`shaders: AdapterInfo { name: … }`), and
`shader: cannot open a shared frame (…); reading frames back` is gone.
Windows' Settings > System > Display > Graphics moves the window's device
(Power saving: the Radeon), and the shaders now follow it.

`upstream-shader-adapter.md` is the text for nsh's issue tracker.

## Shader views in app windows: nsh-platform-windows 0.9.0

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

## Uniforms on OpenGL below GLSL 4.20: wgpu-hal 29.0.4

On Linux nsh opens its shaders' device on OpenGL first. NVIDIA's driver
gives wgpu the 3.3 core context it asks for (`Version: 3.3.0 NVIDIA …`),
so naga writes GLSL 330, which has no `layout(binding = N)` for uniform
blocks. wgpu-hal still took the driver's `GL_ARB_compute_shader` to mean
that the shaders carry their bindings (`SHADER_BINDING_LAYOUT`) and skipped
binding the blocks after linking (`glUniformBlockBinding`): every block
stayed at binding 0, and a shader's `uniforms` (binding 1) read nsh's
built-ins (binding 0) instead. The visualizer's bands, peaks, wave and
history never changed; only what follows `nsh.time` moved.

- `src/gles/adapter.rs`: `SHADER_BINDING_LAYOUT` only from GLSL 4.20 or
  ES 3.10, where naga writes the bindings; below, the blocks and textures
  are bound after linking, as wgpu-hal already does for a context without
  compute shaders.

Mesa (AMD, Intel) gives a 4.6 context for the same request, which was
never affected. Nothing nsh draws uses storage buffers, the one binding
wgpu-hal cannot set after linking. Checked on an RTX 4090 (driver
620.73.04): a uniform set each frame reads back as set, where before it
read `nsh.size.x`. Upstream (`gfx-rs/wgpu` trunk) still has the old test.

## Where the patches are applied

`.cargo/config.toml`'s `[patch.crates-io]`, not `Cargo.toml`'s: nsh builds
in a generated workspace (`.nsh/rust`) that ignores the app's own `[patch]`
tables, so with a patch in `Cargo.toml` only plain `cargo` builds had the
fix, and `nsh package` (the releases) did not. Check that a build used them:
`nsh package -v` prints
`Compiling nsh-engine v0.9.0 (…\.patches\nsh-engine)`,
`Compiling nsh-platform-windows v0.9.0 (…\.patches\nsh-platform-windows)` and
`Compiling wgpu-hal v29.0.4 (…/.patches/wgpu-hal)`;
without the path, the crates.io copy was built. The patched `nsh-engine` and
`wgpu-hal` are built for every target, Android's too; `nsh-platform-windows`
for Windows alone.

Remove an entry in `.cargo/config.toml` and its folder once a release
(nsh's, or wgpu's that nsh moves to) has the fix.

A patch only replaces the version it is: on an nsh upgrade, cargo leaves
the old one out (`warning: patch … was not used in the crate graph`) and
builds the crates.io copy, without the fix. Copy the new release's crate
here (without `.cargo_vcs_info.json`, `Cargo.lock` and `Cargo.toml.orig`),
carry over the lines marked `Patched (618 Player)`, and check that cargo
prints no such warning.

## Why the folder's name starts with a dot

`nsh package` decides whether the runner links WebKitGTK (Linux) and
WebView2 (Windows) by searching every `.rs` file under the app's crate for
`WebView` or `web_view`, skipping `target` and folders whose names start
with a dot. These crates are full of both, so as `patches/` every package
linked a web view the app never makes: on Linux, a WebKitGTK the user had to
install for nothing. Keep any vendored Rust source in a dot folder, and
`WebView` out of `src/`'s code and comments.
