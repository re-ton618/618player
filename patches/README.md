# Patched crates

## nsh-platform-windows 0.7.1

The crate from crates.io with one line added: `crate::shader::reveal();` at
the top of `render::window_frame` (`src/render.rs`), as `render::frame`
already has.

Why: a shader view first draws on a texture shared between Direct3D 12 and
Direct3D 11. Where that texture cannot be opened (`OpenSharedFence` fails
with `E_INVALIDARG`, seen on an AMD Radeon integrated GPU), the view is
queued to go back to reading its frames back, and `reveal` does that before
the next frame. Only `render::frame` called it; windows made with
`desktop::window` (618 Player's main window) draw through `window_frame`,
so the view stayed queued and drew nothing, forever.

Remove the `[patch.crates-io]` entry in `Cargo.toml` and this folder once an
nsh release has the fix.
