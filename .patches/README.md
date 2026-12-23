# Patched crates

One crate from crates.io, with the lines marked `Patched (618 Player)`. It
is in `.cargo/config.toml`'s `[patch.crates-io]`. To see what the patch
changes, compare it with the crate in the registry:
`git diff --no-index %USERPROFILE%\.cargo\registry\src\<index>\wgpu-hal-30.0.2\src .patches\wgpu-hal\src`.

Never patch a crate the app's `Cargo.toml` names itself (`nsh-core`,
`nsh-base`, `nsh-platform-*`, `nsh-updater`, `nsh-extra`): since 0.10 the
CLI reads such a crate patched to a path as nsh built from a checkout
(`rust_app.rs` `nsh_dependencies`, `checkout_of`) and stops every
`nsh build`, `run` and `package` with
`… depends on nsh-platform-windows at …/.patches/nsh-platform-windows, which is in no nsh checkout`.
Crates the app only reaches through nsh's (`wgpu-hal`) are not checked.

## Dropped in 0.10.1: shaders on the window's GPU (nsh-engine)

A desktop with a graphics card and the CPU's integrated GPU both enabled
(here: an RTX 4090 the monitor is on, and a Ryzen 7800X3D's Radeon) drew
the visualizer on the Radeon and copied every frame to the 4090 through
system memory: the window's Direct3D 11 device is on the default adapter
(nsh-platform-windows `gfx.rs`, `D3D11CreateDevice(None, …)`), while
nsh-engine asked wgpu for `PowerPreference::LowPower` (`shader.rs`), the
integrated GPU. The texture the two devices share cannot be opened across
GPUs.

Until 0.10.0 a patch of nsh-engine's had the entry of `backend_order` that
asks for Direct3D 12 alone take the adapter whose LUID is DXGI's default
adapter's (`shader_surfaces::window_adapter`). nsh 0.10.1 does it itself:
`shader.rs` `power_preference` asks wgpu for `PowerPreference::None` there,
which leaves the adapters in the order DXGI lists them (wgpu-hal 30.0.2
`auxil/dxgi/factory.rs` lists them with `EnumAdapters1`), so the first is
the one `D3D11CreateDevice(None, …)` makes the window's device on. The two
differ only where that adapter has no Direct3D 12: the patch then took the
low-power one, nsh takes the next DXGI lists.

Not checked on that machine with 0.10.1. To check:
`RUST_LOG=nsh_engine::shader=debug,nsh_platform_windows::shader=debug`
names the adapter (`shaders: AdapterInfo { name: … }`), and
`shader: cannot open a shared frame (…); reading frames back` must not be
there. Windows' Settings > System > Display > Graphics moves the window's
device (Power saving: the Radeon), and the shaders are to follow it.

## Dropped in 0.10.1: shader views in app windows (nsh-platform-windows)

Until 0.9, `crate::shader::reveal();` at the top of `render::window_frame`
(`src/render.rs`), as `render::frame` has; 0.10.0 lacked it, and its CLI no
longer built with nsh-platform-windows patched (above). nsh 0.10.1 has the
line.

What it fixes: a shader view first draws on a texture shared between
Direct3D 12 and Direct3D 11. Where that texture cannot be opened, the view
is queued to go back to reading its frames back, and `reveal` does that
before the next frame. Only `render::frame` called it every frame; windows
made with `desktop::window` (618 Player's main window) draw through
`window_frame`, so the view stayed queued, blank, until the window's
visibility changed (`Surface::visibility_changed` calls `reveal`).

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
read `nsh.size.x`. Upstream (`gfx-rs/wgpu` trunk, and 30.0.2 that nsh 0.11
uses) still has the old test.

## Where the patch is applied

`.cargo/config.toml`'s `[patch.crates-io]`, not `Cargo.toml`'s: nsh builds
in a generated workspace (`.nsh/rust`) that until nsh 0.11 ignored the app's
own `[patch]` tables, so with a patch in `Cargo.toml` only plain `cargo`
builds had the fix, and `nsh package` (the releases) did not. Check that a
build used it: `nsh package -v` prints
`Compiling wgpu-hal v30.0.2 (…/.patches/wgpu-hal)`;
without the path, the crates.io copy was built. It is built for every
target, Android's too.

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
