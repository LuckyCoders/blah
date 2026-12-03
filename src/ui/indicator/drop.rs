//! The Drop indicator: a translucent water drop sitting on macOS Liquid Glass, filled with
//! uneven swirling food coloring that stirs with liquid momentum as you speak.

use super::{Hud, Look, Phase};
use crate::prefs::DropColor;
use rune::{Color, El, ElementShader, ShaderSpec, ShaderUniforms, SystemMaterial, el};
use std::sync::LazyLock;

static DROP_SHADER: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(include_str!("drop.wgsl")));

/// The 5 sRGB tones of a fluid palette: translucent water base, concentrated dye plume,
/// vivid secondary dye wash, billowing core cloud, and glassy meniscus rim tint.
pub(super) type FluidPalette = [[f32; 3]; 5];

pub(super) const DROP_SKY: FluidPalette = [
    [0.54, 0.80, 1.00], // clear icy sky-water tint
    [0.20, 0.48, 0.98], // deep cobalt food coloring
    [0.42, 0.72, 1.00], // bright cerulean wash
    [0.96, 0.99, 1.00], // milky cloud plume
    [0.80, 0.92, 1.00], // icy pearl rim
];

pub(super) const DROP_SUNSET: FluidPalette = [
    [0.62, 0.54, 0.88], // luminous smoky lavender water
    [1.00, 0.50, 0.12], // vivid tangerine food coloring
    [0.74, 0.64, 0.96], // glowing violet-lavender wash
    [0.95, 0.91, 1.00], // soft pearlescent lilac-white core
    [0.88, 0.82, 0.98], // pale lilac rim
];

pub(super) const DROP_EMERALD: FluidPalette = [
    [0.14, 0.72, 0.64], // clear aqua-teal water
    [0.04, 0.38, 0.36], // deep ocean-teal food coloring
    [0.18, 0.88, 0.74], // bright turquoise wash
    [0.36, 0.97, 0.56], // glowing emerald-lime core
    [0.70, 0.98, 0.90], // seafoam-mint rim
];

pub(super) const DROP_NOTICE: FluidPalette = [
    [0.94, 0.30, 0.36], // translucent ruby-rose water
    [0.84, 0.12, 0.24], // deep crimson food coloring
    [1.00, 0.46, 0.30], // vivid coral-vermilion wash
    [1.00, 0.92, 0.90], // warm pearl-blush cloud
    [1.00, 0.82, 0.80], // warm rose rim
];

pub(super) fn fluid_palette(look: &Look) -> FluidPalette {
    if look.phase == Phase::Notice {
        return DROP_NOTICE;
    }
    match look.drop_color {
        DropColor::Sky => DROP_SKY,
        DropColor::Sunset => DROP_SUNSET,
        DropColor::Emerald => DROP_EMERALD,
    }
}

pub(super) fn drop(hud: &Hud, look: &Look) -> El {
    const SIZE: f32 = 48.0;
    let radius = SIZE / 2.0;

    let (flow, stir, voice, processing, palette) = if hud.still.get() {
        (1.4, 0.6, 0.0, super::processing(look.phase), fluid_palette(look))
    } else {
        (hud.flow, hud.stir, hud.turbulence.clamp(0.0, 1.0), hud.processing, hud.drop_colors)
    };

    let notice = if look.phase == Phase::Notice { 1.0 } else { 0.0 };
    let mut uniforms = ShaderUniforms::new()
        .f32(flow)
        .f32(stir)
        .f32(voice)
        .f32(processing)
        .f32(notice);
    for rgb in palette {
        uniforms = uniforms.f32(rgb[0]).f32(rgb[1]).f32(rgb[2]);
    }

    let shader = ElementShader::new(&*DROP_SHADER).uniforms(uniforms);
    // The shader draws translucent food-coloring fluid and wet reflections over native macOS
    // Liquid Glass (`NSGlassEffectView`), which bends and reflects whatever sits behind the drop.
    let fluid = el().size(SIZE, SIZE).fill(Color::WHITE).shader(shader);
    let drop = el()
        .size(SIZE, SIZE)
        .radius(radius)
        .clip_rounded(radius)
        .fill(Color::WHITE.alpha(0.05))
        .system_material(SystemMaterial::Glass)
        .shadow(3.0, 12.0, Color::BLACK.alpha(0.22))
        .child(fluid);

    // Keep the outer glass footprint fixed so macOS `NSGlassEffectView` never relayouts per frame;
    // all voice motion lives smoothly inside the GPU fluid shader.
    el().padding(10.0).child(drop)
}
