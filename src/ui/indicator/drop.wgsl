// Translucent water drop sitting on a glassy surface, containing uneven billowing food
// coloring clouds that stir with liquid momentum as you speak.
//
// Uniform layout (packed into u_rune.params via rune_param):
//   0: flow        — continuous organic drift time
//   1: stir        — integrated rotational stir angle (driven by liquid inertia)
//   2: voice       — smoothed voice turbulence [0, 1]
//   3: processing  — 0 while listening, 1 while transcribing/pasting
//   4: notice      — 1.0 when showing the problem exclamation mark
//   5..7:   water_rgb  (sRGB) — faint clear-water tint
//   8..10:  deep_rgb   (sRGB) — rich concentrated food-coloring dye
//   11..13: mid_rgb    (sRGB) — luminous mid-tone dye wash
//   14..16: cloud_rgb  (sRGB) — billowing milky / bright core cloud
//   17..19: rim_rgb    (sRGB) — glassy meniscus reflection hue

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn mod289_3(x: vec3<f32>) -> vec3<f32> {
    return x - floor(x * (1.0 / 289.0)) * 289.0;
}

fn mod289_2(x: vec2<f32>) -> vec2<f32> {
    return x - floor(x * (1.0 / 289.0)) * 289.0;
}

fn permute3(x: vec3<f32>) -> vec3<f32> {
    return mod289_3(((x * 34.0) + 1.0) * x);
}

// Isotropic 2D Simplex noise.
fn snoise(v: vec2<f32>) -> f32 {
    let C = vec4<f32>(
        0.211324865405187,
        0.366025403784439,
        -0.577350269189626,
        0.024390243902439
    );

    var i = floor(v + dot(v, C.yy));
    let x0 = v - i + dot(i, C.xx);

    let i1 = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), x0.x > x0.y);
    var x12 = x0.xyxy + C.xxzz;
    x12 = vec4<f32>(x12.xy - i1, x12.zw);

    i = mod289_2(i);
    let p = permute3(permute3(i.y + vec3<f32>(0.0, i1.y, 1.0)) + i.x + vec3<f32>(0.0, i1.x, 1.0));

    var m = max(vec3<f32>(0.5) - vec3<f32>(dot(x0, x0), dot(x12.xy, x12.xy), dot(x12.zw, x12.zw)), vec3<f32>(0.0));
    m = m * m;
    m = m * m;

    let x = 2.0 * fract(p * C.www) - 1.0;
    let h = abs(x) - 0.5;
    let ox = floor(x + 0.5);
    let a0 = x - ox;

    m *= 1.79284291400159 - 0.85373472095314 * (a0 * a0 + h * h);

    let g = vec3<f32>(
        a0.x * x0.x + h.x * x0.y,
        a0.y * x12.x + h.y * x12.y,
        a0.z * x12.z + h.z * x12.w
    );
    return 130.0 * dot(m, g);
}

fn rot2(a: f32) -> mat2x2<f32> {
    let s = sin(a);
    let c = cos(a);
    return mat2x2<f32>(c, -s, s, c);
}

// Gentle 2-scale diffeomorphic curl displacement: broad primary current + delicate secondary
// fluid tongues, bounded so the fluid bends into lush scalloped ink clouds without folding.
fn curl_warp(p: vec2<f32>, t: f32) -> vec2<f32> {
    let e1 = 0.08;
    let q1 = p * 0.78 + vec2<f32>(t * 0.21, -t * 0.17);
    let dy1 = (snoise(q1 + vec2<f32>(0.0, e1)) - snoise(q1 - vec2<f32>(0.0, e1))) / (2.0 * e1);
    let dx1 = (snoise(q1 + vec2<f32>(e1, 0.0)) - snoise(q1 - vec2<f32>(e1, 0.0))) / (2.0 * e1);

    let e2 = 0.06;
    let q2 = p * 1.42 + vec2<f32>(-t * 0.26 + 4.1, t * 0.22 - 2.7);
    let dy2 = (snoise(q2 + vec2<f32>(0.0, e2)) - snoise(q2 - vec2<f32>(0.0, e2))) / (2.0 * e2);
    let dx2 = (snoise(q2 + vec2<f32>(e2, 0.0)) - snoise(q2 - vec2<f32>(e2, 0.0))) / (2.0 * e2);

    let raw = vec2<f32>(dy1, -dx1) * 0.145 + vec2<f32>(dy2, -dx2) * 0.036;
    return raw / (1.0 + length(raw) * 0.85);
}

// Soft volumetric ink cloud in water (Gaussian density with diffused watercolor falloff).
fn ink_plume(p: vec2<f32>, center: vec2<f32>, radius: vec2<f32>, angle: f32) -> f32 {
    let rel = rot2(angle) * (p - center);
    let scaled = rel / radius;
    return exp(-dot(scaled, scaled));
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let flow = rune_param(0u);
    let stir = rune_param(1u);
    let voice = clamp(rune_param(2u), 0.0, 1.0);
    let processing = clamp(rune_param(3u), 0.0, 1.0);
    let notice = rune_param(4u);

    let water_rgb = vec3<f32>(rune_param(5u),  rune_param(6u),  rune_param(7u));
    let deep_rgb  = vec3<f32>(rune_param(8u),  rune_param(9u),  rune_param(10u));
    let mid_rgb   = vec3<f32>(rune_param(11u), rune_param(12u), rune_param(13u));
    let cloud_rgb = vec3<f32>(rune_param(14u), rune_param(15u), rune_param(16u));
    let rim_rgb   = vec3<f32>(rune_param(17u), rune_param(18u), rune_param(19u));

    // Unit disk centered at (0, 0), y-down matching screen coordinates.
    let p = (in.uv - vec2<f32>(0.5)) * 2.0;
    let r = length(p);
    let px = 2.0 / max(min(u_rune.pixel_size.x, u_rune.pixel_size.y), 1.0);
    let aa = max(fwidth(r), px);
    let disk_alpha = 1.0 - smoothstep(1.0 - aa * 1.15, 1.0 + aa * 0.25, r);
    if (disk_alpha <= 0.001) {
        return vec4<f32>(0.0);
    }

    // 3D sessile water drop dome normal.
    let rc = min(r, 0.999);
    let r2 = rc * rc;
    let z = sqrt(max(1.0 - r2, 0.0001));
    var N = normalize(vec3<f32>(p.x, p.y, z * 0.72));

    // Subtle voice-driven capillary ripple on the water surface.
    if (voice > 0.005) {
        let dir = p / max(r, 0.001);
        let ripple = sin(r * 8.0 - flow * 7.0) * voice * 0.030 * (1.0 - r2) * smoothstep(0.08, 0.45, r);
        N = normalize(N + vec3<f32>(dir * ripple, 0.0));
    }

    // Snell's law refraction into water (n = 1.333): magnifies the interior and bends
    // suspended food coloring along the curved drop meniscus.
    let V = vec3<f32>(0.0, 0.0, 1.0);
    let R_ray = refract(-V, N, 1.0 / 1.333);

    // Two refracted depths for real 3D liquid parallax inside the droplet.
    let p_deep  = p * 0.86 + R_ray.xy * 0.36;
    let p_cloud = p * 0.78 + R_ray.xy * 0.18;

    // Smooth vortex + diffeomorphic curl advection: organic scalloped ink clouds that swirl
    // gracefully as you speak without ever kinking or pinching.
    let curl_amp = 0.78 + voice * 0.48 + processing * 0.18;
    let c1 = curl_warp(p_deep, flow);
    let c2 = curl_warp(p_cloud + c1 * 0.45, flow * 0.84 + 2.9);

    // Viscous differential spin: interior fluid leads slightly ahead of wall-hugging fluid.
    let spin_deep  = (stir * 0.38 + processing * flow * 0.32) * (0.55 + 0.45 * exp(-r2 * 0.9));
    let spin_cloud = (stir * 0.50 + processing * flow * 0.44) * (0.60 + 0.40 * exp(-r2 * 0.8));

    let q_deep  = rot2(spin_deep)  * (p_deep  + c1 * curl_amp);
    let q_cloud = rot2(spin_cloud) * (p_cloud + c2 * (curl_amp * 0.88));

    let t = flow;
    let swell = 1.0 + voice * 0.12;

    // 1. Concentrated deep food coloring — 2 bold billowing plumes drifting around the drop.
    let d1_pos = vec2<f32>(cos(t * 0.38 + 0.5) * 0.44, sin(t * 0.33 + 0.2) * 0.44);
    let d2_pos = vec2<f32>(cos(t * 0.27 + 3.4) * 0.50, sin(t * 0.41 + 2.6) * 0.40);
    let deep_raw = ink_plume(q_deep, d1_pos, vec2<f32>(0.78, 0.54) * swell, t * 0.28)
                 + ink_plume(q_deep, d2_pos, vec2<f32>(0.70, 0.50) * swell, -t * 0.24 + 1.3) * 0.86;

    // 2. Soft mid-tone dye wash bridging clear water and concentrated dye.
    let m1_pos = vec2<f32>(cos(t * 0.31 + 1.9) * 0.38, sin(t * 0.37 + 1.2) * 0.38);
    let m2_pos = vec2<f32>(cos(t * 0.43 + 4.3) * 0.46, sin(t * 0.26 + 4.0) * 0.44);
    let mid_raw = ink_plume(q_deep,  m1_pos, vec2<f32>(0.92, 0.72), t * 0.20 + 0.7)
                + ink_plume(q_cloud, m2_pos, vec2<f32>(0.84, 0.64), -t * 0.26 + 2.2) * 0.82;

    // 3. Billowing luminous core cloud (like the soft milky heart in the blue sphere,
    //    pearlescent lilac in orange-purple, and glowing emerald in teal).
    let cl1_pos = vec2<f32>(cos(t * 0.35 + 2.4) * 0.24, sin(t * 0.42 + 0.8) * 0.26 + 0.10);
    let cl2_pos = vec2<f32>(cos(t * 0.47 + 5.2) * 0.30, sin(t * 0.31 + 3.1) * 0.22 - 0.06);
    let cloud_raw = ink_plume(q_cloud, cl1_pos, vec2<f32>(0.68, 0.48) * swell, t * 0.30 + 0.4)
                  + ink_plume(q_cloud, cl2_pos, vec2<f32>(0.54, 0.42) * swell, -t * 0.25 + 1.8) * 0.70;

    // One gentle low-frequency wisp modulation gives feathered watercolor dispersion edges.
    let wisp = snoise(q_cloud * 1.15 + vec2<f32>(t * 0.18, -t * 0.14)) * 0.14;
    let deep_conc  = smoothstep(0.22, 1.12, deep_raw + wisp);
    let mid_conc   = smoothstep(0.16, 1.04, mid_raw - wisp * 0.5);
    let interior_mask = 1.0 - 0.42 * pow(rc, 2.2);
    let cloud_conc = smoothstep(0.30, 1.08, (cloud_raw + wisp * 0.65) * interior_mask);

    // Uneven dye density (0 = crystal-clear water window, 1 = dense billowing dye/cloud).
    let pigment = clamp(deep_conc * 0.74 + mid_conc * 0.40 + cloud_conc * 0.84, 0.0, 1.0);

    // Layer fluid colors smoothly: clear tinted water -> luminous mid dye -> rich deep dye -> soft cloud.
    var col = mix(water_rgb, mid_rgb, mid_conc * 0.84);
    col = mix(col, deep_rgb, deep_conc * 0.88);
    col = mix(col, cloud_rgb, cloud_conc * 0.94);

    // Soft meniscus optical depth right inside the curved wall.
    let inner_ring = smoothstep(0.72, 0.94, rc) * (1.0 - smoothstep(0.94, 1.0, rc));
    col = mix(col, deep_rgb * 0.88, inner_ring * 0.28);

    // Water-drop dome lighting:
    let L_key = normalize(vec3<f32>(-0.46, -0.62, 0.64));
    let L_caustic = normalize(vec3<f32>(0.44, 0.58, 0.68));
    let ndl = max(dot(N, L_key), 0.0);
    col *= 0.94 + 0.09 * ndl;

    // Transmitted internal caustic glow focused in the lower-right interior of the clear drop.
    let caustic_dir = pow(max(dot(N, L_caustic), 0.0), 3.4);
    let caustic_arc = caustic_dir * smoothstep(0.24, 0.80, rc) * (1.0 - smoothstep(0.84, 0.98, rc));
    let caustic_tint = mix(mid_rgb, vec3<f32>(1.0), 0.60);
    col += caustic_tint * caustic_arc * (0.24 + 0.16 * (1.0 - pigment));

    // Glassy Fresnel meniscus rim — hue-matched, delicate, directional.
    let fresnel = pow(1.0 - z, 3.0);
    let p_dir = p / max(r, 0.0001);
    let top_left  = pow(clamp(dot(p_dir, normalize(vec2<f32>(-0.56, -0.83))) * 0.5 + 0.5, 0.0, 1.0), 2.4);
    let bot_right = pow(clamp(dot(p_dir, normalize(vec2<f32>(0.56, 0.83))) * 0.5 + 0.5, 0.0, 1.0), 3.2);

    let rim_glow = smoothstep(0.76, 0.975, rc) * (0.14 + 0.42 * top_left + 0.22 * bot_right);
    let rim_color = mix(rim_rgb, vec3<f32>(1.0), 0.25 + 0.45 * top_left);
    col = mix(col, rim_color, clamp(rim_glow * 0.62, 0.0, 0.68));

    let rim_catch = smoothstep(0.92, 0.985, rc) * (1.0 - smoothstep(0.985, 1.0, rc));
    col += rim_color * rim_catch * (0.14 + 0.55 * top_left + 0.24 * bot_right);

    // Sleek curved wet-glass sky reflection hugging the upper-left dome curvature, plus a
    // delicate opposing wet exit-glint on the lower-right rim (real water-drop optics).
    let arc_rad = abs(rc - 0.76);
    let arc_profile = exp(-(arc_rad * arc_rad) / 0.0055);
    let arc_span = pow(clamp(dot(p_dir, normalize(vec2<f32>(-0.54, -0.84))), 0.0, 1.0), 11.0);
    let sky_arc = arc_profile * arc_span;

    let bot_rad = abs(rc - 0.84);
    let bot_profile = exp(-(bot_rad * bot_rad) / 0.006);
    let bot_span = pow(clamp(dot(p_dir, normalize(vec2<f32>(0.54, 0.84))), 0.0, 1.0), 14.0);
    let exit_arc = bot_profile * bot_span;

    let H = normalize(L_key + V);
    let wet_sheen = pow(max(dot(N, H), 0.0), 14.0) * 0.09;
    let wet_edge_glint = pow(max(dot(N, H), 0.0), 54.0) * 0.14 * smoothstep(0.38, 0.82, rc);
    let wet_reflection = sky_arc * 0.52 + exit_arc * 0.22 + wet_sheen + wet_edge_glint;
    col += vec3<f32>(0.98, 0.99, 1.0) * wet_reflection;

    // Subtle silky micro-grain (tactile organic finish like the reference).
    let grain = (hash21(floor(in.pos.xy) + vec2<f32>(13.7, 29.3)) - 0.5) * 0.022;
    col = clamp(col + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0));

    // True water-drop variable clarity (Beer-Lambert):
    // - Clear water gaps stay genuinely transparent (~0.11..0.24) so live macOS Liquid Glass
    //   refraction behind the drop shines straight through.
    // - Uneven billowing food-coloring plumes rise smoothly to 0.78..0.85 for lush color presence.
    // - Wet reflections & directional Fresnel meniscus catch the light cleanly.
    var alpha = mix(0.11, 0.84, pow(pigment, 0.94));
    let rim_alpha = fresnel * (0.30 + 0.38 * top_left + 0.18 * bot_right) + rim_catch * (0.26 + 0.44 * top_left);
    alpha = max(alpha, clamp(0.10 + rim_alpha + wet_reflection * 0.80 + caustic_arc * 0.22, 0.0, 0.92));

    // Crisp exclamation mark for Notice / Problem state.
    if (notice > 0.5) {
        let d_stem = sd_segment(p, vec2<f32>(0.0, -0.38), vec2<f32>(0.0, 0.08)) - 0.084;
        let d_dot  = length(p - vec2<f32>(0.0, 0.34)) - 0.090;
        let d_mark = min(d_stem, d_dot);
        let mark_shadow = 1.0 - smoothstep(-0.02, 0.16, d_mark);
        let mark_fill   = 1.0 - smoothstep(-aa * 0.6, aa * 0.9, d_mark);
        col = mix(col, deep_rgb * 0.28, mark_shadow * 0.38);
        col = mix(col, vec3<f32>(1.0), mark_fill);
        alpha = max(alpha, mark_fill * 0.98);
    }

    let final_alpha = clamp(alpha * disk_alpha, 0.0, 1.0);
    return rune_from_srgb(vec4<f32>(col, final_alpha));
}
