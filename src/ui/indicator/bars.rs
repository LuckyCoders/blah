//! The Liquid Glass Bars indicator: a native macOS Liquid Glass capsule with curved bevel
//! optics, subtle voice-reactive caustic shimmer, and slender acoustic bars whose count
//! adapts cleanly to the chosen width and height.

use super::{Hud, Look, Phase};
use crate::prefs::{BARS_HEIGHT_RANGE, BARS_WIDTH_RANGE};
use rune::{Color, El, ElementShader, ShaderSpec, ShaderUniforms, SystemMaterial, el};
use std::sync::LazyLock;

static BARS_SHADER: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(include_str!("bars.wgsl")));

const MIN_BARS: usize = 9;
const MAX_BARS: usize = 45;
const BAR_WIDTH: f32 = 1.9;
const TARGET_PITCH: f32 = 4.15;

pub(super) fn bars(hud: &Hud, look: &Look, dark: bool) -> El {
    let width = look.bars_size.0.clamp(*BARS_WIDTH_RANGE.start(), *BARS_WIDTH_RANGE.end());
    let height = look.bars_size.1.clamp(*BARS_HEIGHT_RANGE.start(), *BARS_HEIGHT_RANGE.end());
    let radius = height / 2.0;

    // Choose an odd bar count that keeps the slender ~4.15 pt spacing comfortable at any width.
    let inset_x = (radius * 0.90).clamp(11.5, 20.0);
    let span_x = (width - 2.0 * inset_x - BAR_WIDTH).max(1.0);
    let mut bar_count = ((span_x / TARGET_PITCH).round() as usize + 1).clamp(MIN_BARS, MAX_BARS);
    if bar_count % 2 == 0 {
        bar_count = (bar_count + 1).min(MAX_BARS);
    }

    let speaking = matches!(look.phase, Phase::Listening | Phase::HandsFree | Phase::Preview);
    let notice = if look.phase == Phase::Notice { 1.0 } else { 0.0 };
    let still = hud.still.get();
    let time = if still { 1.2 } else { hud.age };
    let working = if still { super::processing(look.phase) } else { hud.processing };
    let voice = if still {
        if speaking { 0.45 } else { 0.0 }
    } else if speaking {
        (hud.voice * 3.8).clamp(0.0, 1.0).powf(0.62)
    } else {
        0.0
    };

    let mut uniforms = ShaderUniforms::new()
        .f32(time)
        .f32(voice)
        .f32(working)
        .f32(notice)
        .f32(if dark { 1.0 } else { 0.0 })
        .f32(bar_count as f32);

    let center = (bar_count - 1) as f32 * 0.5;
    let wave_scale = (hud.wave.len() as f32 - 1.0) / center.max(1.0);
    for index in 0..bar_count {
        let i = index as f32;
        // -1 at the left end, 1 at the right.
        let across = (i - center) / center.max(1.0);
        let bell = 0.24 + 0.76 * (-(across / 0.56).powi(2)).exp();
        let amp = if look.phase == Phase::Notice {
            0.0
        } else if still {
            if speaking {
                let pose = 0.42 + 0.58 * (0.5 + 0.5 * (i * 1.15).sin());
                (0.55 * bell * pose).clamp(0.0, 1.0)
            } else {
                (0.32 * bell).clamp(0.0, 1.0)
            }
        } else {
            // Pull from the rolling voice energy trail radiating outward from the center bar,
            // modulated by gentle per-bar organic harmonics so syllables feel alive and musical.
            let dist = ((i - center).abs() * wave_scale.min(1.15)) as usize;
            let trail = hud.wave[dist.min(hud.wave.len() - 1)];
            let harmonic = 0.5 + 0.5
                * (time * (7.2 + (i * 1.63).sin() * 2.4) + i * 2.1).sin()
                * (time * (4.1 + (i * 0.91).cos() * 1.6) + i * 1.2).cos();
            let spoken = trail * bell * (0.38 + 0.62 * harmonic) * (1.0 - working);
            // Calm traveling light wave while transcribing or pasting.
            let glide = working * 0.42 * bell * (0.5 + 0.5 * (time * 4.4 - across * 4.2).sin()).powf(1.4);
            // Whisper of idle breathing when listening quietly so the bars feel awake.
            let idle = if speaking { 0.045 * bell * (0.5 + 0.5 * (time * 2.2 + i * 0.45).sin()) * (1.0 - working) } else { 0.0 };
            (spoken + glide + idle).clamp(0.0, 1.0)
        };
        uniforms = uniforms.f32(amp);
    }

    let shader = ElementShader::new(&*BARS_SHADER).uniforms(uniforms);
    let glass_content = el().size(width, height).fill(Color::WHITE).shader(shader);
    let fallback_fill = if dark { Color::BLACK.alpha(0.18) } else { Color::WHITE.alpha(0.18) };
    let pill = el()
        .size(width, height)
        .radius(radius)
        .clip_rounded(radius)
        .fill(fallback_fill)
        .system_material(SystemMaterial::Glass)
        .shadow(4.0, 14.0, Color::BLACK.alpha(if dark { 0.30 } else { 0.16 }))
        .child(glass_content);

    el().padding(10.0).child(pill)
}
