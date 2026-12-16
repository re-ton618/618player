# Patched crates

Two crates from crates.io, each with the lines marked `Patched (618 Player)`.
Both are in `.cargo/config.toml`'s `[patch.crates-io]`. To see what a patch
changes, compare it with the crate in the registry:
`git diff --no-index %USERPROFILE%\.cargo\registry\src\<index>\nsh-engine-0.10.0\src .patches\nsh-engine\src`.

Never patch a crate the app's `Cargo.toml` names itself (`nsh-core`,
`nsh-base`, `nsh-platform-*`, `nsh-updater`, `nsh-extra`): since 0.10 the
CLI reads such a crate patched to a path as nsh built from a checkout
(`rust_app.rs` `nsh_dependencies`, `checkout_of`) and stops every
`nsh build`, `run` and `package` with
`… depends on nsh-platform-windows at …/.patches/nsh-platform-windows, which is in no nsh checkout`.
Crates the app only reaches through nsh's (`nsh-engine`, `wgpu-hal`) are
not checked.

## Shaders on the window's GPU: nsh-engine 0.10.0

A desktop with a graphics card and the CPU's integrated GPU both enabled
(here: an RTX 4090 the monitor is on, and a Ryzen 7800X3D's Radeon) drew
the visualizer on the Radeon and copied every frame to the 4090 through
system memory: the window's Direct3D 11 device is on the default adapter
(nsh-platform-windows `gfx.rs`, `D3D11CreateDevice(None, …)`), while
nsh-engine asked wgpu for `PowerPreference::LowPower` (`shader.rs`), the
integrated GPU. The texture the two devices share cannot be opened across
GPUs.

- `src/shader.rs`, `Renderer::new_with_vulkan_guard`: on Windows, the
  entry of `backend_order` that asks for Direct3D 12 alone takes
  `shader_surfaces::window_adapter`, and the low-power adapter as before
  where that is `None`. Other backends and platforms are as they were.
- `src/shader_surfaces_windows.rs`, `window_adapter`: Direct3D 12's adapter
  whose LUID is DXGI's default adapter's (`CreateDXGIFactory1`,
  `EnumAdapters1(0)`), the one `D3D11CreateDevice(None, …)` makes the
  window's device on. Windows' per-app graphics preference reorders that
  enumeration, so the shaders follow the window.

Until 0.9 this was two patches: nsh-platform-windows read the LUID of its
own Direct3D 11 device (`gfx::adapter`) and handed it to a
`Renderer::open_on_adapter` of nsh-engine's. 0.10 refuses the
nsh-platform-windows patch (above), so nsh-engine now finds the same
adapter itself. It differs only where the window's device is not on DXGI's
default adapter: WARP, when the hardware one failed to open.

Checked on that machine (0.9's form of the patch) with
`RUST_LOG=nsh_engine::shader=debug,nsh_platform_windows::shader=debug`: the
log names the adapter (`shaders: AdapterInfo { name: … }`), and
`shader: cannot open a shared frame (…); reading frames back` is gone.
Windows' Settings > System > Display > Graphics moves the window's device
(Power saving: the Radeon), and the shaders now follow it.

`upstream-shader-adapter.md` is the text for nsh's issue tracker.

## Dropped in 0.10: shader views in app windows (nsh-platform-windows)

Until 0.9, `crate::shader::reveal();` at the top of `render::window_frame`
(`src/render.rs`), as `render::frame` has. 0.10.0 still lacks it, and the
CLI no longer builds with nsh-platform-windows patched (above).

What it fixed: a shader view first draws on a texture shared between
Direct3D 12 and Direct3D 11. Where that texture cannot be opened, the view
is queued to go back to reading its frames back, and `reveal` does that
before the next frame. Only `render::frame` calls it every frame; windows
made with `desktop::window` (618 Player's main window) draw through
`window_frame`, so the view stays queued, blank, until the window's
visibility changes (`Surface::visibility_changed` calls `reveal`). With the adapter patch above, the texture opens on a machine whose
window GPU has Direct3D 12; it still fails where that GPU has none, after
a device loss that moves the window to another adapter, and with a driver
without shared fences. Fix 2 of `upstream-shader-adapter.md` is the report.

## Uniforms on OpenGL below GLSL 4.20: wgpu-hal 30.0.2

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
read `nsh.size.x`. Upstream (`gfx-rs/wgpu` trunk, and 30.0.2 that nsh 0.10
uses) still has the old test.

## Where the patches are applied

`.cargo/config.toml`'s `[patch.crates-io]`, not `Cargo.toml`'s: nsh builds
in a generated workspace (`.nsh/rust`) that ignores the app's own `[patch]`
tables, so with a patch in `Cargo.toml` only plain `cargo` builds had the
fix, and `nsh package` (the releases) did not. Check that a build used them:
`nsh package -v` prints
`Compiling nsh-engine v0.10.0 (…\.patches\nsh-engine)` and
`Compiling wgpu-hal v30.0.2 (…/.patches/wgpu-hal)`;
without the path, the crates.io copy was built. Both are built for every target,
Android's too.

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
