// Liquid Glass Bars indicator: a crystal-clear optical glass bevel and 21 finely shaded
// acoustic bars layered directly over native macOS Liquid Glass (`NSGlassEffectView`).
//
// Uniform layout (packed into u_rune.params via rune_param):
//   0: time       — animation clock in seconds
//   1: voice      — smoothed voice energy [0, 1]
//   2: processing — 0 while listening, 1 while transcribing/pasting
//   3: notice     — 1.0 when showing a problem / nothing detected
//   4: dark       — 1.0 in Dark Mode, 0.0 in Light Mode
//   5: bar_count  — number of bars (21.0)
//   6..26: bar[0..21] — normalized bar amplitudes [0, 1]

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

fn capsule_normal(p: vec2<f32>, half_span: f32) -> vec2<f32> {
    let clamped_x = clamp(p.x, -half_span, half_span);
    let delta = p - vec2<f32>(clamped_x, 0.0);
    let len = length(delta);
    if (len < 0.0001) {
        return vec2<f32>(0.0, select(-1.0, 1.0, p.y >= 0.0));
    }
    return delta / len;
}

fn sd_bar(p: vec2<f32>, cx: f32, hw: f32, hh: f32) -> f32 {
    let dx = abs(p.x - cx);
    let dy = max(abs(p.y) - max(hh - hw, 0.0), 0.0);
    return length(vec2<f32>(dx, dy)) - hw;
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let time       = rune_param(0u);
    let voice      = clamp(rune_param(1u), 0.0, 1.0);
    let processing = clamp(rune_param(2u), 0.0, 1.0);
    let notice     = clamp(rune_param(3u), 0.0, 1.0);
    let dark       = clamp(rune_param(4u), 0.0, 1.0);
    let count_f    = max(rune_param(5u), 1.0);
    let count      = u32(count_f + 0.5);

    let size = u_rune.size;
    let half = size * 0.5;
    let p = (in.uv - vec2<f32>(0.5)) * size;
    let radius = half.y;
    let half_span = max(half.x - radius, 0.0);

    let px = 1.0 / max(u_rune.scale, 1.0);
    let d_pill = sd_rounded_box(p, half, radius);
    let pill_mask = 1.0 - smoothstep(-px * 0.75, px * 0.5, d_pill);
    if (pill_mask <= 0.001) {
        return vec4<f32>(0.0);
    }

    let edge_dist = max(-d_pill, 0.0);
    let n2 = capsule_normal(p, half_span);
    let ny = p.y / max(half.y, 1.0);
    let nx = p.x / max(half.x, 1.0);

    // -------------------------------------------------------------------------
    // 1. Native macOS Liquid Glass optical bevel (ultra-clear center so real
    //    NSGlassEffectView refraction behind the pill does the heavy lifting)
    // -------------------------------------------------------------------------
    let inner_cup = smoothstep(0.0, radius * 0.9, edge_dist);
    let bevel_band = exp(-edge_dist / 3.2);

    // Keep the center crystal clear (~0.08..0.11 alpha) so native Liquid Glass bends the desktop.
    let tint_dark  = mix(vec3<f32>(0.10, 0.12, 0.17), vec3<f32>(0.04, 0.05, 0.08), inner_cup);
    let tint_light = mix(vec3<f32>(1.00, 1.00, 1.00), vec3<f32>(0.93, 0.96, 1.00), inner_cup);
    var col = mix(tint_light, tint_dark, dark);
    var alpha = mix(mix(0.22, 0.09, inner_cup), mix(0.20, 0.10, inner_cup), dark);

    // Subtle convex glass-lens top reflection sweeping softly across the upper third.
    let top_sheen = exp(-pow((ny + 0.62) / 0.36, 2.0)) * (1.0 - 0.30 * nx * nx) * smoothstep(0.0, 2.0, edge_dist);
    let sheen_amt = top_sheen * mix(0.30, 0.12, dark);
    col += vec3<f32>(0.97, 0.99, 1.00) * sheen_amt;
    alpha = max(alpha, sheen_amt * 0.75);

    // Signature Apple Liquid Glass diagonal specular bevel:
    // bright crisp rim catch on upper-left & top edge, opposing refracted catch on lower-right.
    let rim_hairline = exp(-pow(max(edge_dist - 0.45, 0.0) / 0.65, 2.0));
    let rim_soft     = exp(-pow(max(edge_dist - 1.35, 0.0) / 1.9, 2.0));

    let diag_tl = pow(clamp(dot(n2, normalize(vec2<f32>(-0.42, -0.91))) * 0.5 + 0.5, 0.0, 1.0), 2.4);
    let diag_br = pow(clamp(dot(n2, normalize(vec2<f32>(0.42, 0.91))) * 0.5 + 0.5, 0.0, 1.0), 3.0);
    let top_edge = pow(clamp(-n2.y, 0.0, 1.0), 1.8);
    let end_curve = smoothstep(half_span - 3.0, half.x, abs(p.x));

    // Delicate chromatic dispersion right at the curved end-cap glass fillet.
    let disp = rim_hairline * end_curve * mix(0.14, 0.24, dark);
    let prism = vec3<f32>(
        disp * clamp(n2.x * 0.5 + 0.5, 0.0, 1.0),
        disp * 0.28,
        disp * clamp(-n2.x * 0.5 + 0.5, 0.0, 1.0)
    );

    // Crisp Liquid Glass outer specular catch.
    let rim_spec = rim_hairline * (0.18 + 0.78 * diag_tl + 0.48 * diag_br + 0.22 * top_edge);
    let rim_glow = rim_soft * (0.12 + 0.44 * diag_tl + 0.28 * diag_br);
    let rim_col = mix(vec3<f32>(1.00, 1.00, 1.00), vec3<f32>(0.90, 0.95, 1.00), dark);

    // Subtle dark refractive depth groove just inside the bevel (makes the glass edge read as thick crystal).
    let depth_groove = exp(-pow(max(edge_dist - 2.3, 0.0) / 1.8, 2.0));
    col = mix(col, vec3<f32>(0.02, 0.03, 0.06), depth_groove * mix(0.10, 0.22, dark));

    // In light mode, a razor-thin cool outer contact line keeps clear glass defined over white pages.
    let outer_contact = exp(-pow(edge_dist / 0.55, 2.0)) * (1.0 - dark) * (1.0 - diag_tl * 0.55);
    col = mix(col, vec3<f32>(0.52, 0.58, 0.68), outer_contact * 0.34);

    col += rim_col * (rim_spec * mix(0.88, 0.68, dark) + rim_glow * mix(0.32, 0.22, dark)) + prism;
    alpha = max(alpha, clamp(rim_spec * mix(0.76, 0.72, dark) + rim_glow * 0.30 + outer_contact * 0.26, 0.0, 0.92));

    // Whisper-soft voice-reactive caustic light pooled along the bottom inner glass lip:
    // stays nearly invisible at silence and blooms gently in cool pearl-blue as you speak.
    let active_energy = clamp(voice * (1.0 - notice) + processing * 0.48 * (1.0 - notice), 0.0, 1.0);
    let lip_y = exp(-pow((ny - 0.90) / 0.32, 2.0));
    let lip_wave = 0.72 + 0.28 * sin(nx * 3.2 - time * 2.6);
    let lip_x = exp(-pow(nx / (0.48 + 0.28 * active_energy), 2.0));
    let lip_glow = lip_y * lip_x * lip_wave * (0.10 + 0.90 * active_energy);

    let caustic_cool = mix(vec3<f32>(0.44, 0.76, 1.00), vec3<f32>(0.84, 0.88, 1.00), 0.5 + 0.5 * sin(nx * 2.0 + time * 1.4));
    let caustic_warn = vec3<f32>(1.00, 0.38, 0.28);
    let caustic_col = mix(caustic_cool, caustic_warn, notice);
    let lip_intensity = mix(0.24, 0.44, dark) * mix(lip_glow, lip_y * exp(-nx * nx * 1.6) * 0.70, notice);
    col += caustic_col * lip_intensity;
    alpha = max(alpha, lip_intensity * 0.60);

    // -------------------------------------------------------------------------
    // 2. Slender acoustic bars with subtle internal glass sheen & bloom
    // -------------------------------------------------------------------------
    let inset_x = clamp(half.y * 0.90, 11.5, 20.0);
    let bar_w = 1.9;
    let bar_hw = bar_w * 0.5;
    let span_x = max(size.x - 2.0 * inset_x - bar_w, 1.0);
    let pitch = span_x / max(count_f - 1.0, 1.0);
    let min_hh = bar_hw;
    let max_hh = max(half.y - clamp(half.y * 0.34, 4.4, 7.6), bar_hw + 1.0);

    var glow_accum = 0.0;
    var bar_cov = 0.0;
    var bar_amp_hit = 0.0;
    var bar_local_y = 0.0;

    let est_idx = (p.x + half.x - inset_x - bar_hw) / pitch;
    let i_start = max(i32(floor(est_idx)) - 2, 0);
    let i_end = min(i32(ceil(est_idx)) + 2, i32(count) - 1);

    for (var i = i_start; i <= i_end; i = i + 1) {
        let fi = f32(i);
        let cx = -half.x + inset_x + bar_hw + fi * pitch;
        let amp = clamp(rune_param(6u + u32(i)), 0.0, 1.0);
        let hh = mix(min_hh, max_hh, amp);
        let d = sd_bar(p, cx, bar_hw, hh);

        if (amp > 0.04 || notice > 0.5) {
            let g_radius = mix(2.2, 4.5, amp);
            let g = exp(-max(d, 0.0) / g_radius) * (0.14 + 0.86 * amp);
            glow_accum += g;
        }

        let cov = 1.0 - smoothstep(-px * 0.65, px * 0.65, d);
        if (cov > bar_cov) {
            bar_cov = cov;
            bar_amp_hit = amp;
            bar_local_y = abs(p.y) / max(hh, 0.001);
        }
    }

    // Soft ambient bloom behind tall active bars.
    let glow_tint = mix(caustic_cool, vec3<f32>(1.0, 0.40, 0.28), notice);
    let glow_strength = clamp(glow_accum, 0.0, 1.2) * mix(0.10, 0.26, dark);
    col += glow_tint * glow_strength;
    alpha = max(alpha, glow_strength * 0.45);

    // Bar foreground shading:
    // - Dark mode: crisp luminous pearl-white bars with subtle vertical core glow
    // - Light mode: crisp smoked obsidian-graphite bars with clean presence
    // - Notice: refined warm coral-vermilion
    let core_sheen = 1.0 - 0.14 * bar_local_y * bar_local_y;
    let bar_dark_col  = mix(vec3<f32>(0.80, 0.86, 0.95), vec3<f32>(1.00, 1.00, 1.00), 0.35 + 0.65 * bar_amp_hit) * core_sheen;
    let bar_light_col = mix(vec3<f32>(0.22, 0.26, 0.34), vec3<f32>(0.08, 0.10, 0.15), 0.35 + 0.65 * bar_amp_hit) * (0.94 + 0.08 * (1.0 - bar_local_y));
    let bar_normal_col = mix(bar_light_col, bar_dark_col, dark);
    let bar_notice_col = mix(vec3<f32>(0.88, 0.25, 0.18), vec3<f32>(1.00, 0.44, 0.32), dark) * core_sheen;
    let bar_col = mix(bar_normal_col, bar_notice_col, notice);

    let bar_opacity = mix(mix(0.48, 0.96, pow(bar_amp_hit, 0.52)), 0.95, notice);
    let fg_mix = bar_cov * bar_opacity;

    col = mix(col, bar_col, fg_mix);
    alpha = max(alpha, fg_mix);

    // Subtle micro-grain to keep smooth glass gradients free of banding.
    let grain = (hash21(floor(in.pos.xy) + vec2<f32>(7.1, 19.3)) - 0.5) * 0.012;
    col = clamp(col + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0));

    let final_alpha = clamp(alpha * pill_mask, 0.0, 1.0);
    return rune_from_srgb(vec4<f32>(col, final_alpha));
}
