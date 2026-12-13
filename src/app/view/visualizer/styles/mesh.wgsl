// A point of the mesh: column `column` on row `row` of the past (-1: now);
// nothing past the columns and rows kept.
fn mesh_cell(row: i32, column: i32) -> f32 {
    if (column >= COLUMNS || row >= ROWS) {
        return 0.0;
    }
    if (row < 0) {
        return live(column);
    }
    return kept(row, column);
}

// The mesh's height, 0 to 1, `across` from its middle on row `row`.
fn mesh_value(across: f32, row: i32) -> f32 {
    let at = abs(across) / MESH_SPACING;
    let below = floor(at);
    let column = i32(below);
    return mix(mesh_cell(row, column), mesh_cell(row, column + 1), at - below);
}

// Where on the screen, down, the mesh is at `x` (points) on row `row`,
// `z` deep.
fn mesh_y(x: f32, z: f32, row: i32, size: vec2f) -> f32 {
    let focal = size.y * MESH_FOCAL;
    let across = (x - size.x * 0.5) * z / focal;
    let value = mesh_value(across, row);
    return size.y * MESH_HORIZON + (MESH_CAMERA - value * MESH_HEIGHT) * focal / z;
}

// A point's color on the mesh, `across` from the middle, `value` high.
fn mesh_hue(across: f32, value: f32) -> vec3f {
    return tint(clamp(abs(across) / (MESH_SPACING * f32(COLUMNS)), 0.0, 1.0), value);
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let p = uv * size;
    let focal = size.y * MESH_FOCAL;
    let horizon = size.y * MESH_HORIZON;
    let bass = uniforms.energy.x;
    let accent = uniforms.accent.rgb;
    let ground = uniforms.ground.rgb;
    let scroll = uniforms.motion.y;
    let parity = i32(uniforms.motion.z) % 2;

    // The sky: a glow on the horizon that beats with the bass.
    var color = ground + accent * exp(-abs(p.y - horizon) / (size.y * 0.06)) * (0.08 + 0.3 * bass);
    // The lines over it: the most covering one's color and how much, and
    // their glow.
    var ink = vec3f(0.0);
    var cover = 0.0;
    var glow = vec3f(0.0);

    // The highest of the nearer lines here, on the screen, and the nearest
    // line's place, depth and height.
    var top = 1e9;
    var near_y = 1e9;
    var near_z = MESH_NEAR;
    var near_v = 0.0;
    for (var line = -1; line < MESH_LINES; line = line + 1) {
        var row = -1;
        var age = 0.0;
        if (line >= 0) {
            row = 2 * line + parity;
            age = f32(row) + scroll;
        }
        let z = MESH_NEAR + age * MESH_STEP;
        let across = (p.x - size.x * 0.5) * z / focal;
        let value = mesh_value(across, row);
        let y = horizon + (MESH_CAMERA - value * MESH_HEIGHT) * focal / z;
        let fog = exp(-age * MESH_FOG);

        // The line, where no nearer one hides it.
        if (abs(p.y - y) < 8.0 && y < top + 1.0) {
            let slope = mesh_y(p.x + 1.0, z, row, size) - y;
            let away = abs(p.y - y) / sqrt(1.0 + slope * slope);
            let width = 0.6 + 1.4 * value;
            let shown = (1.0 - smoothstep(top, top + 1.0, y)) * fog;
            let core = (1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, away)) * shown;
            let hue = mesh_hue(across, value);
            if (core > cover) {
                cover = core;
                ink = mix(hue * (0.5 + 0.9 * value), vec3f(1.0), 0.25 * value);
            }
            glow += hue * exp(-away / 3.0) * 0.3 * value * shown;
        }

        // Below it, over the nearer lines: the face between, and the
        // columns across it.
        if (p.y >= y) {
            var depth = z;
            var height = value;
            if (line < 0) {
                // Before the nearest line: its skirt, then the flat floor.
                let floor_depth = MESH_CAMERA * focal / max(p.y - horizon, 1e-3);
                depth = min(floor_depth, z);
                height = select(0.0, value * 0.5, floor_depth >= z);
            } else {
                let t = clamp((near_y - p.y) / max(near_y - y, 1e-3), 0.0, 1.0);
                depth = mix(near_z, z, t);
                height = mix(near_v, value, t);
            }
            let wide = (p.x - size.x * 0.5) * depth / focal;
            let apart = MESH_SPACING * focal / depth;
            let off = abs(fract(wide / MESH_SPACING + 0.5) - 0.5) * apart;
            let fade = exp(-max(depth - MESH_NEAR, 0.0) / MESH_STEP * MESH_FOG);
            let hue = mesh_hue(wide, height);
            color = ground + hue * (0.03 + 0.22 * height) * fade;
            let column = (1.0 - smoothstep(0.4, 1.4, off)) * smoothstep(2.0, 6.0, apart) * fade * 0.75;
            if (column > cover) {
                cover = column;
                ink = hue * (0.4 + 0.8 * height);
            }
            break;
        }
        top = min(top, y);
        near_y = y;
        near_z = z;
        near_v = value;
    }
    return finish(mix(color, ink, cover) + glow, uv);
}
