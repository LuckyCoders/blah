package io.github.kopenkinda.blah

import android.animation.ValueAnimator
import android.graphics.Canvas
import android.graphics.ColorFilter
import android.graphics.LinearGradient
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.graphics.drawable.Drawable
import android.os.Build
import android.view.animation.DecelerateInterpolator
import kotlin.math.min
import kotlin.math.pow

/**
 * Optical Liquid Glass rendering for Android, ported from Blah's desktop `bars.wgsl` shader.
 *
 * Uses AGSL (`RuntimeShader`) on Android 13+ (API 33+) for per-pixel SDF optical bevels,
 * refractive depth grooves, chromatic edge dispersion, convex lens highlights, animated
 * voice-reactive caustics, soft elevation shadows, and optical-bloom acoustic bars.
 * Falls back cleanly to multi-layer Canvas shading on Android 12 (API 31-32).
 */
internal object LiquidGlass {
    const val MAX_BARS = 31
    const val TRAY_RADIUS_DP = 28f
    const val BLUR_RADIUS_DP = 24

    /**
     * Liquid Glass Pill + Acoustic Bars shader: faithful AGSL port of `src/ui/indicator/bars.wgsl`,
     * extended with a physically grounded soft elevation shadow and subtle transmitted caustic bounce.
     * Coordinates are evaluated in logical dp so optical thicknesses match desktop across all DPIs.
     */
    private const val PILL_BARS_AGSL = """
        uniform float2 uCenter;
        uniform float2 uSize;
        uniform float uDensity;
        uniform float uDark;
        uniform float uBlurred;
        uniform float uTime;
        uniform float uVoice;
        uniform float uProcessing;
        uniform float uPress;
        uniform float uBarsAlpha;
        uniform float uBarCount;
        uniform float uBars[31];

        float hash21(float2 p) {
            float2 q = fract(p * float2(123.34, 456.21));
            q += dot(q, q + 45.32);
            return fract(q.x * q.y);
        }

        float sdRoundedBox(float2 p, float2 b, float r) {
            float2 q = abs(p) - b + float2(r);
            return min(max(q.x, q.y), 0.0) + length(max(q, float2(0.0))) - r;
        }

        float2 capsuleNormal(float2 p, float halfSpan) {
            float clampedX = clamp(p.x, -halfSpan, halfSpan);
            float2 delta = p - float2(clampedX, 0.0);
            float len = length(delta);
            if (len < 0.0001) {
                return float2(0.0, p.y >= 0.0 ? 1.0 : -1.0);
            }
            return delta / len;
        }

        float sdBar(float2 p, float cx, float hw, float hh) {
            float dx = abs(p.x - cx);
            float dy = max(abs(p.y) - max(hh - hw, 0.0), 0.0);
            return length(float2(dx, dy)) - hw;
        }

        half4 main(float2 fragCoord) {
            float d = max(uDensity, 1.0);
            float px = 1.0 / d;
            float2 p = (fragCoord - uCenter) / d;
            float2 halfSize = uSize * 0.5;
            float radius = min(halfSize.x, halfSize.y);
            float halfSpan = max(halfSize.x - radius, 0.0);

            float dPill = sdRoundedBox(p, halfSize, radius);
            float pillMask = 1.0 - smoothstep(-px * 0.75, px * 0.55, dPill);

            // 1. Soft elevation + contact shadow cast cleanly outside the floating glass capsule.
            float dAmb = sdRoundedBox(p - float2(0.0, 4.5), halfSize - float2(0.5), max(radius - 0.5, 1.0));
            float dCon = sdRoundedBox(p - float2(0.0, 1.6), halfSize - float2(0.2), max(radius - 0.2, 1.0));
            float ambShadow = exp(-max(dAmb, 0.0) / 8.5) * smoothstep(22.0, -2.0, dAmb);
            float conShadow = exp(-max(dCon, 0.0) / 2.6) * smoothstep(7.0, -1.0, dCon);
            float outside = 1.0 - pillMask;
            float shadowAlpha = (ambShadow * mix(0.18, 0.44, uDark) + conShadow * mix(0.11, 0.28, uDark)) * outside;
            float activeEnergy = clamp(uVoice + uProcessing * 0.48 + uPress * 0.35, 0.0, 1.0);
            // Subtle cool caustic light refracted downward onto the surface when speaking.
            float floorCaustic = exp(-max(dAmb, 0.0) / 5.5) * exp(-pow(p.x / max(halfSize.x * 0.72, 1.0), 2.0)) * activeEnergy * outside;
            float3 shadowCol = mix(float3(0.06, 0.09, 0.16), float3(0.01, 0.015, 0.03), uDark);
            shadowCol += float3(0.32, 0.64, 1.0) * floorCaustic * mix(0.24, 0.38, uDark);
            shadowAlpha = clamp(shadowAlpha + floorCaustic * mix(0.08, 0.16, uDark), 0.0, 0.68);

            if (pillMask <= 0.001) {
                return half4(clamp(shadowCol, 0.0, 1.0) * shadowAlpha, shadowAlpha);
            }

            float edgeDist = max(-dPill, 0.0);
            float2 n2 = capsuleNormal(p, halfSpan);
            float ny = p.y / max(halfSize.y, 1.0);
            float nx = p.x / max(halfSize.x, 1.0);

            // 2. Crystal-clear optical glass body (dark obsidian crystal in dark mode, pure glass in light mode).
            float innerCup = smoothstep(0.0, radius * 0.90, edgeDist);
            float3 tintDark = mix(float3(0.12, 0.15, 0.22), float3(0.035, 0.045, 0.075), innerCup);
            float3 tintLight = mix(float3(1.00, 1.00, 1.00), float3(0.92, 0.955, 1.00), innerCup);
            float3 col = mix(tintLight, tintDark, uDark);

            // Keep center clear so the frosted app behind shines through; deepen slightly if system blur is off.
            float blurBoost = mix(0.18, 0.0, uBlurred);
            float alpha = mix(mix(0.36, 0.13, innerCup), mix(0.32, 0.13, innerCup), uDark) + blurBoost;

            // Gentle internal ambient sky bounce at top and delicate lower-lens meniscus reflection.
            float lensGrad = smoothstep(-0.85, 0.85, ny);
            col += mix(float3(0.05, 0.06, 0.08), float3(0.08, 0.11, 0.16), uDark) * (1.0 - lensGrad) * (1.0 - innerCup * 0.45);
            float bottomBounce = exp(-pow((ny - 0.84) / 0.22, 2.0)) * (1.0 - 0.32 * nx * nx) * smoothstep(0.0, 2.0, edgeDist);
            col += mix(float3(0.95, 0.98, 1.00), float3(0.70, 0.82, 0.98), uDark) * bottomBounce * mix(0.14, 0.09, uDark);

            // Convex glass-lens top reflection sweeping softly across the upper third.
            float topSheen = exp(-pow((ny + 0.62) / 0.34, 2.0)) * (1.0 - 0.30 * nx * nx) * smoothstep(0.0, 2.2, edgeDist);
            float sheenAmt = topSheen * mix(0.38, 0.16, uDark);
            col += float3(0.97, 0.99, 1.00) * sheenAmt;
            alpha = max(alpha, sheenAmt * 0.75);

            // Tactile internal press glow.
            if (uPress > 0.005) {
                float pressGlow = uPress * (0.45 + 0.55 * (1.0 - innerCup * 0.5));
                col += mix(float3(0.75, 0.88, 1.0), float3(0.55, 0.78, 1.0), uDark) * pressGlow * mix(0.18, 0.22, uDark);
                alpha = max(alpha, pressGlow * 0.30);
            }

            // 3. Signature Liquid Glass diagonal specular bevel: crisp upper-left & top catch,
            //    opposing refracted lower-right catch, soft inner specular halo, and depth groove.
            float rimHairline = exp(-pow(max(edgeDist - 0.50, 0.0) / 0.68, 2.0));
            float rimSoft     = exp(-pow(max(edgeDist - 1.45, 0.0) / 2.05, 2.0));

            float diagTl  = pow(max(clamp(dot(n2, normalize(float2(-0.42, -0.91))) * 0.5 + 0.5, 0.0, 1.0), 0.0001), 2.4);
            float diagBr  = pow(max(clamp(dot(n2, normalize(float2( 0.42,  0.91))) * 0.5 + 0.5, 0.0, 1.0), 0.0001), 3.0);
            float topEdge = pow(max(clamp(-n2.y, 0.0, 1.0), 0.0001), 1.8);
            float endCurve = smoothstep(halfSpan - 3.5, halfSize.x, abs(p.x));

            // Delicate chromatic dispersion right at the curved end-cap glass fillet.
            float disp = rimHairline * endCurve * mix(0.16, 0.28, uDark);
            float3 prism = float3(
                disp * clamp(n2.x * 0.5 + 0.5, 0.0, 1.0),
                disp * 0.30,
                disp * clamp(-n2.x * 0.5 + 0.5, 0.0, 1.0)
            );

            // Crisp outer specular catch + soft refracted halo.
            float pressBoost = 1.0 + uPress * 0.25;
            float rimSpec = rimHairline * (0.20 + 0.80 * diagTl + 0.52 * diagBr + 0.24 * topEdge) * pressBoost;
            float rimGlow = rimSoft     * (0.14 + 0.46 * diagTl + 0.30 * diagBr) * pressBoost;
            float3 rimCol = mix(float3(1.00, 1.00, 1.00), float3(0.90, 0.95, 1.00), uDark);

            // Subtle dark refractive depth groove just inside the bevel (makes the edge read as thick crystal).
            float depthGroove = exp(-pow(max(edgeDist - 2.5, 0.0) / 1.9, 2.0));
            col = mix(col, float3(0.015, 0.025, 0.055), depthGroove * mix(0.14, 0.32, uDark));

            // In light mode, a razor-thin cool outer contact line keeps clear glass defined over white apps.
            float outerContact = exp(-pow(edgeDist / 0.60, 2.0)) * (1.0 - uDark) * (1.0 - diagTl * 0.55);
            col = mix(col, float3(0.46, 0.52, 0.64), outerContact * 0.42);

            col += rimCol * (rimSpec * mix(0.92, 0.78, uDark) + rimGlow * mix(0.34, 0.26, uDark)) + prism;
            alpha = max(alpha, clamp(rimSpec * mix(0.82, 0.78, uDark) + rimGlow * 0.34 + outerContact * 0.32, 0.0, 0.95));

            // 4. Voice-reactive caustic light pooled along the bottom inner glass lip.
            float lipY = exp(-pow((ny - 0.88) / 0.34, 2.0));
            float lipWave = 0.72 + 0.28 * sin(nx * 3.2 - uTime * 2.6);
            float lipX = exp(-pow(nx / (0.48 + 0.28 * activeEnergy), 2.0));
            float lipGlow = lipY * lipX * lipWave * (0.14 + 0.86 * activeEnergy);
            float3 causticCool = mix(float3(0.42, 0.76, 1.00), float3(0.84, 0.88, 1.00), 0.5 + 0.5 * sin(nx * 2.0 + uTime * 1.4));
            float lipIntensity = mix(0.32, 0.58, uDark) * lipGlow * max(uBarsAlpha, uPress * 0.65);
            col += causticCool * lipIntensity;
            alpha = max(alpha, lipIntensity * 0.64);

            // 5. Slender acoustic bars with subtle internal glass sheen & pearl-blue bloom.
            if (uBarsAlpha > 0.005 && uBarCount >= 1.0) {
                float insetX = clamp(halfSize.y * 0.86, 14.0, 23.0);
                float barW = 2.40;
                float barHw = barW * 0.5;
                float spanX = max(uSize.x - 2.0 * insetX - barW, 1.0);
                float pitch = spanX / max(uBarCount - 1.0, 1.0);
                float minHh = barHw;
                float maxHh = max(halfSize.y - clamp(halfSize.y * 0.32, 5.5, 9.2), barHw + 1.5);

                float glowAccum = 0.0;
                float barCov = 0.0;
                float barAmpHit = 0.0;
                float barLocalY = 0.0;

                for (int i = 0; i < 31; i++) {
                    float fi = float(i);
                    if (fi >= uBarCount) break;
                    float cx = -halfSize.x + insetX + barHw + fi * pitch;
                    if (abs(p.x - cx) > pitch * 2.5 + 7.0) continue;
                    float amp = clamp(uBars[i], 0.0, 1.0);
                    float hh = mix(minHh, maxHh, amp);
                    float db = sdBar(p, cx, barHw, hh);

                    if (amp > 0.04) {
                        float gRadius = mix(2.8, 5.8, amp);
                        glowAccum += exp(-max(db, 0.0) / gRadius) * (0.16 + 0.84 * amp);
                    }

                    float cov = 1.0 - smoothstep(-px * 0.65, px * 0.65, db);
                    if (cov > barCov) {
                        barCov = cov;
                        barAmpHit = amp;
                        barLocalY = abs(p.y) / max(hh, 0.001);
                    }
                }

                float glowStrength = clamp(glowAccum, 0.0, 1.35) * mix(0.16, 0.36, uDark) * uBarsAlpha;
                col += causticCool * glowStrength;
                alpha = max(alpha, glowStrength * 0.48);

                float coreSheen = 1.0 - 0.14 * barLocalY * barLocalY;
                float3 barDarkCol  = mix(float3(0.80, 0.86, 0.95), float3(1.00, 1.00, 1.00), 0.35 + 0.65 * barAmpHit) * coreSheen;
                float3 barLightCol = mix(float3(0.22, 0.26, 0.34), float3(0.08, 0.10, 0.15), 0.35 + 0.65 * barAmpHit) * (0.94 + 0.08 * (1.0 - barLocalY));
                float3 barCol = mix(barLightCol, barDarkCol, uDark);

                float barOpacity = mix(0.48, 0.96, pow(max(barAmpHit, 0.0001), 0.52));
                float fgMix = barCov * barOpacity * uBarsAlpha;
                col = mix(col, barCol, fgMix);
                alpha = max(alpha, fgMix);
            }

            // Subtle micro-grain to keep smooth glass gradients free of banding.
            float grain = (hash21(floor(fragCoord) + float2(7.1, 19.3)) - 0.5) * 0.012;
            col = clamp(col + float3(grain), 0.0, 1.0);

            float glassA = clamp(alpha * pillMask, 0.0, 1.0);
            float3 glassPremul = col * glassA;
            float3 shadowPremul = clamp(shadowCol, 0.0, 1.0) * shadowAlpha;
            float3 outRgb = glassPremul + shadowPremul * (1.0 - glassA);
            float outA = glassA + shadowAlpha * (1.0 - glassA);
            return half4(clamp(outRgb, 0.0, 1.0), clamp(outA, 0.0, 1.0));
        }
    """

    /**
     * Liquid Glass Key shader: capsule glass lens with optical bevel, depth groove, chromatic
     * end-cap dispersion, convex top reflection, elevation shadow, subtle action-key sapphire tint,
     * and luminous interactive press bloom.
     */
    private const val KEY_AGSL = """
        uniform float2 uCenter;
        uniform float2 uSize;
        uniform float uDensity;
        uniform float uDark;
        uniform float uBlurred;
        uniform float uAction;
        uniform float uPress;

        float hash21(float2 p) {
            float2 q = fract(p * float2(123.34, 456.21));
            q += dot(q, q + 45.32);
            return fract(q.x * q.y);
        }

        float sdRoundedBox(float2 p, float2 b, float r) {
            float2 q = abs(p) - b + float2(r);
            return min(max(q.x, q.y), 0.0) + length(max(q, float2(0.0))) - r;
        }

        float2 capsuleNormal(float2 p, float halfSpan) {
            float clampedX = clamp(p.x, -halfSpan, halfSpan);
            float2 delta = p - float2(clampedX, 0.0);
            float len = length(delta);
            if (len < 0.0001) {
                return float2(0.0, p.y >= 0.0 ? 1.0 : -1.0);
            }
            return delta / len;
        }

        half4 main(float2 fragCoord) {
            float d = max(uDensity, 1.0);
            float px = 1.0 / d;
            float2 p = (fragCoord - uCenter) / d;
            float2 halfSize = uSize * 0.5;
            float radius = min(halfSize.x, halfSize.y);
            float halfSpan = max(halfSize.x - radius, 0.0);

            float dKey = sdRoundedBox(p, halfSize, radius);
            float mask = 1.0 - smoothstep(-px * 0.75, px * 0.55, dKey);

            // Soft elevation shadow cast cleanly outside each glass key so clear glass never grays out.
            float dAmb = sdRoundedBox(p - float2(0.0, 2.8), halfSize - float2(0.4), max(radius - 0.4, 1.0));
            float dCon = sdRoundedBox(p - float2(0.0, 1.0), halfSize - float2(0.15), max(radius - 0.15, 1.0));
            float amb = exp(-max(dAmb, 0.0) / 4.8) * smoothstep(12.0, -1.5, dAmb);
            float con = exp(-max(dCon, 0.0) / 1.8) * smoothstep(5.0, -1.0, dCon);
            float shadowAlpha = (amb * mix(0.14, 0.36, uDark) + con * mix(0.10, 0.24, uDark)) * (1.0 - mask);
            float3 shadowCol = mix(float3(0.08, 0.11, 0.18), float3(0.01, 0.015, 0.03), uDark);

            if (mask <= 0.001) {
                return half4(shadowCol * shadowAlpha, shadowAlpha);
            }

            float edgeDist = max(-dKey, 0.0);
            float2 n2 = capsuleNormal(p, halfSpan);
            float ny = p.y / max(halfSize.y, 1.0);
            float nx = p.x / max(halfSize.x, 1.0);

            float innerCup = smoothstep(0.0, radius * 0.90, edgeDist);
            float3 neutralDark  = mix(float3(0.11, 0.14, 0.20), float3(0.035, 0.045, 0.070), innerCup);
            float3 neutralLight = mix(float3(1.00, 1.00, 1.00), float3(0.93, 0.96, 1.00), innerCup);
            float3 actionDark   = mix(float3(0.16, 0.42, 0.84), float3(0.07, 0.27, 0.64), innerCup);
            float3 actionLight  = mix(float3(0.24, 0.56, 1.00), float3(0.09, 0.43, 0.96), innerCup);

            float3 col = mix(
                mix(neutralLight, neutralDark, uDark),
                mix(actionLight, actionDark, uDark),
                uAction
            );

            float blurBoost = mix(0.14, 0.0, uBlurred);
            float baseAlpha = mix(mix(0.38, 0.15, innerCup), mix(0.32, 0.14, innerCup), uDark) + blurBoost;
            float actionAlpha = mix(mix(0.76, 0.58, innerCup), mix(0.62, 0.42, innerCup), uDark);
            float alpha = mix(baseAlpha, actionAlpha, uAction);

            // Convex top-lens reflection + delicate lower-lens meniscus reflection.
            float topSheen = exp(-pow((ny + 0.60) / 0.36, 2.0)) * (1.0 - 0.28 * nx * nx) * smoothstep(0.0, 2.0, edgeDist);
            float sheenAmt = topSheen * mix(mix(0.36, 0.16, uDark), mix(0.22, 0.16, uDark), uAction);
            col += float3(0.97, 0.99, 1.00) * sheenAmt;
            alpha = max(alpha, sheenAmt * 0.70);
            float bottomBounce = exp(-pow((ny - 0.84) / 0.22, 2.0)) * (1.0 - 0.30 * nx * nx) * smoothstep(0.0, 2.0, edgeDist);
            col += mix(float3(0.95, 0.98, 1.00), float3(0.70, 0.82, 0.98), uDark) * bottomBounce * mix(0.13, 0.08, uDark);

            // Luminous glass bloom on press.
            if (uPress > 0.005) {
                float bloom = uPress * (0.55 + 0.45 * exp(-nx * nx * 1.4));
                col += mix(float3(0.70, 0.85, 1.0), float3(0.62, 0.82, 1.0), uDark) * bloom * mix(0.24, 0.26, uDark);
                alpha = max(alpha, bloom * 0.38);
            }

            // Signature diagonal specular bevel + depth groove + chromatic end-cap dispersion.
            float rimHairline = exp(-pow(max(edgeDist - 0.45, 0.0) / 0.62, 2.0));
            float rimSoft     = exp(-pow(max(edgeDist - 1.35, 0.0) / 1.85, 2.0));
            float diagTl  = pow(max(clamp(dot(n2, normalize(float2(-0.42, -0.91))) * 0.5 + 0.5, 0.0, 1.0), 0.0001), 2.4);
            float diagBr  = pow(max(clamp(dot(n2, normalize(float2( 0.42,  0.91))) * 0.5 + 0.5, 0.0, 1.0), 0.0001), 3.0);
            float topEdge = pow(max(clamp(-n2.y, 0.0, 1.0), 0.0001), 1.8);
            float endCurve = smoothstep(halfSpan - 3.0, halfSize.x, abs(p.x));

            float disp = rimHairline * endCurve * mix(0.12, 0.22, uDark);
            float3 prism = float3(
                disp * clamp(n2.x * 0.5 + 0.5, 0.0, 1.0),
                disp * 0.26,
                disp * clamp(-n2.x * 0.5 + 0.5, 0.0, 1.0)
            );

            float pressBoost = 1.0 + uPress * 0.30;
            float rimSpec = rimHairline * (0.18 + 0.78 * diagTl + 0.48 * diagBr + 0.22 * topEdge) * pressBoost;
            float rimGlow = rimSoft     * (0.12 + 0.42 * diagTl + 0.26 * diagBr) * pressBoost;
            float3 rimCol = mix(float3(1.00, 1.00, 1.00), float3(0.88, 0.94, 1.00), uDark);

            float depthGroove = exp(-pow(max(edgeDist - 2.2, 0.0) / 1.7, 2.0));
            col = mix(col, float3(0.015, 0.025, 0.055), depthGroove * mix(0.12, 0.28, uDark));

            float outerContact = exp(-pow(edgeDist / 0.55, 2.0)) * (1.0 - uDark) * (1.0 - diagTl * 0.55) * (1.0 - uAction * 0.6);
            col = mix(col, float3(0.46, 0.52, 0.64), outerContact * 0.38);

            col += rimCol * (rimSpec * mix(0.88, 0.72, uDark) + rimGlow * mix(0.30, 0.22, uDark)) + prism;
            alpha = max(alpha, clamp(rimSpec * mix(0.78, 0.74, uDark) + rimGlow * 0.30 + outerContact * 0.28, 0.0, 0.94));

            float grain = (hash21(floor(fragCoord) + float2(11.3, 23.7)) - 0.5) * 0.012;
            col = clamp(col + float3(grain), 0.0, 1.0);

            float glassA = clamp(alpha * mask, 0.0, 1.0);
            float3 outRgb = col * glassA + shadowCol * shadowAlpha * (1.0 - glassA);
            float outA = glassA + shadowAlpha * (1.0 - glassA);
            return half4(clamp(outRgb, 0.0, 1.0), clamp(outA, 0.0, 1.0));
        }
    """

    /**
     * Frosted Liquid Glass keyboard tray shader: top-rounded glass sheet with an optical top bevel,
     * subtle curved shoulder prism, soft downward specular falloff, and ultra-clear dark/light tint
     * so live system blur shines through cleanly instead of turning into gray fog.
     */
    private const val TRAY_AGSL = """
        uniform float2 uSize;
        uniform float uRadius;
        uniform float uDensity;
        uniform float uDark;
        uniform float uBlurred;

        float hash21(float2 p) {
            float2 q = fract(p * float2(123.34, 456.21));
            q += dot(q, q + 45.32);
            return fract(q.x * q.y);
        }

        float sdTopRounded(float2 p, float2 size, float r) {
            // Extend bottom past the viewport so bottom corners stay square while top corners round.
            float2 halfB = float2(size.x * 0.5, (size.y + r * 2.0) * 0.5);
            float2 rel = p - float2(size.x * 0.5, size.y * 0.5 + r);
            float2 q = abs(rel) - halfB + float2(r);
            return min(max(q.x, q.y), 0.0) + length(max(q, float2(0.0))) - r;
        }

        half4 main(float2 fragCoord) {
            float d = max(uDensity, 1.0);
            float px = 1.0 / d;
            float2 p = fragCoord / d;
            float r = min(uRadius, min(uSize.x * 0.5, uSize.y * 0.5));
            float dist = sdTopRounded(p, uSize, r);
            float mask = 1.0 - smoothstep(-px * 0.75, px * 0.55, dist);
            if (mask <= 0.001) {
                return half4(0.0);
            }

            float edgeDist = max(-dist, 0.0);
            float vFrac = clamp(p.y / max(uSize.y, 1.0), 0.0, 1.0);
            float hCenter = (p.x - uSize.x * 0.5) / max(uSize.x * 0.5, 1.0);

            // Clear smoked obsidian glass in dark mode; luminous frosted ice glass in light mode.
            float3 darkBody  = mix(float3(0.075, 0.090, 0.130), float3(0.040, 0.048, 0.072), vFrac);
            float3 lightBody = mix(float3(0.975, 0.985, 1.000), float3(0.925, 0.945, 0.980), vFrac);
            float3 col = mix(lightBody, darkBody, uDark);

            // When real cross-window blur is active, stay genuinely clear (~0.24..0.34).
            // When blur is off (Battery Saver), deepen so keys stay crisp and legible.
            float blurredA   = mix(mix(0.36, 0.44, vFrac), mix(0.24, 0.34, vFrac), uDark);
            float unblurredA = mix(0.90, 0.88, uDark);
            float alpha = mix(unblurredA, blurredA, uBlurred);

            // Only illuminate the top edge and rounded shoulders, tapering cleanly down the sides.
            float topMask = smoothstep(r + 18.0, 0.0, p.y);
            float rimHairline = exp(-pow(max(edgeDist - 0.50, 0.0) / 0.72, 2.0)) * topMask;
            float rimSoft     = exp(-pow(max(edgeDist - 1.80, 0.0) / 3.20, 2.0)) * topMask;
            float depthGroove = exp(-pow(max(edgeDist - 3.00, 0.0) / 2.60, 2.0)) * topMask;

            // Gentle top-sheen arch across the upper lip of the keyboard sheet.
            float topArch = exp(-pow(p.y / 26.0, 2.0)) * (1.0 - 0.25 * hCenter * hCenter) * smoothstep(0.0, 2.0, edgeDist);
            col += mix(float3(1.0, 1.0, 1.0), float3(0.85, 0.92, 1.0), uDark) * topArch * mix(0.24, 0.075, uDark);

            // Subtle chromatic catch on the curved top-left and top-right shoulders.
            float shoulder = smoothstep(uSize.x * 0.5 - r - 6.0, uSize.x * 0.5, abs(p.x - uSize.x * 0.5)) * topMask;
            float prismAmt = rimHairline * shoulder * mix(0.14, 0.22, uDark);
            float3 prism = float3(
                prismAmt * clamp(hCenter * 0.5 + 0.5, 0.0, 1.0),
                prismAmt * 0.28,
                prismAmt * clamp(-hCenter * 0.5 + 0.5, 0.0, 1.0)
            );

            // Dark refractive depth line just beneath the curved top lip.
            col = mix(col, float3(0.015, 0.02, 0.045), depthGroove * mix(0.08, 0.22, uDark));

            float rimBoost = 0.72 + 0.28 * (1.0 - abs(hCenter) * 0.65);
            float3 rimCol = mix(float3(1.0, 1.0, 1.0), float3(0.88, 0.94, 1.0), uDark);
            col += rimCol * (rimHairline * mix(0.85, 0.52, uDark) + rimSoft * mix(0.24, 0.14, uDark)) * rimBoost + prism;
            alpha = max(alpha, clamp((rimHairline * mix(0.75, 0.58, uDark) + rimSoft * 0.20) * rimBoost, 0.0, 0.92));

            // Crisp outer hairline in light mode so the glass sheet separates cleanly over white pages.
            float lightLine = exp(-pow(edgeDist / 0.65, 2.0)) * topMask * (1.0 - uDark);
            col = mix(col, float3(0.48, 0.55, 0.68), lightLine * 0.42);
            alpha = max(alpha, lightLine * 0.38);

            float grain = (hash21(floor(fragCoord) + float2(3.7, 17.1)) - 0.5) * 0.010;
            col = clamp(col + float3(grain), 0.0, 1.0);

            float finalA = clamp(alpha * mask, 0.0, 1.0);
            return half4(col * finalA, finalA);
        }
    """

    /** Creates an AGSL RuntimeShader on API 33+, or null on API 31-32. */
    fun pillShader(): RuntimeShader? =
        if (Build.VERSION.SDK_INT >= 33) RuntimeShader(PILL_BARS_AGSL) else null

    fun keyShader(): RuntimeShader? =
        if (Build.VERSION.SDK_INT >= 33) RuntimeShader(KEY_AGSL) else null

    fun trayShader(): RuntimeShader? =
        if (Build.VERSION.SDK_INT >= 33) RuntimeShader(TRAY_AGSL) else null
}

/**
 * Transparent window background whose outline has rounded top corners, so Android's
 * `Window.setBackgroundBlurRadius` clips cross-window blur cleanly to the curved glass tray.
 */
class RoundedTopWindowDrawable(private val topRadius: Float) : Drawable() {
    override fun draw(canvas: Canvas) {}

    override fun getOutline(outline: Outline) {
        val b = bounds
        if (b.isEmpty) return
        val r = min(topRadius, min(b.width(), b.height()) / 2f)
        // Extending the outline below the bottom clips only the top two corners.
        outline.setRoundRect(b.left, b.top, b.right, b.bottom + r.toInt(), r)
        outline.alpha = 1f
    }

    override fun setAlpha(alpha: Int) {}
    override fun setColorFilter(colorFilter: ColorFilter?) {}

    @Deprecated("Unused by the framework since API 29")
    override fun getOpacity() = PixelFormat.TRANSLUCENT
}

/** Frosted top-rounded Liquid Glass keyboard sheet. */
class GlassTrayDrawable(private val dark: Boolean, private val blurred: Boolean) : Drawable() {
    private val shader = LiquidGlass.trayShader()
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val fallbackRect = RectF()
    private val fallbackPath = Path()

    override fun draw(canvas: Canvas) {
        val b = bounds
        if (b.isEmpty) return
        val density = android.content.res.Resources.getSystem().displayMetrics.density
        if (Build.VERSION.SDK_INT >= 33 && shader != null) {
            shader.setFloatUniform("uSize", b.width() / density, b.height() / density)
            shader.setFloatUniform("uRadius", LiquidGlass.TRAY_RADIUS_DP)
            shader.setFloatUniform("uDensity", density)
            shader.setFloatUniform("uDark", if (dark) 1f else 0f)
            shader.setFloatUniform("uBlurred", if (blurred) 1f else 0f)
            paint.shader = shader
            canvas.drawRect(b, paint)
            paint.shader = null
            return
        }
        // Fallback for API 31-32.
        val r = LiquidGlass.TRAY_RADIUS_DP * density
        fallbackRect.set(b)
        fallbackPath.reset()
        fallbackPath.addRoundRect(fallbackRect, floatArrayOf(r, r, r, r, 0f, 0f, 0f, 0f), Path.Direction.CW)
        paint.style = Paint.Style.FILL
        paint.shader = null
        paint.color = when {
            blurred && dark -> 0x4C0D1018
            blurred -> 0x62F5F8FD
            dark -> 0xE60E1118.toInt()
            else -> 0xE8F1F4FA.toInt()
        }
        canvas.drawPath(fallbackPath, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = density
        paint.color = if (dark) 0x55DDEEFF else 0xCCFFFFFF.toInt()
        canvas.drawPath(fallbackPath, paint)
    }

    override fun setAlpha(alpha: Int) {}
    override fun setColorFilter(colorFilter: ColorFilter?) {}

    @Deprecated("Unused by the framework since API 29")
    override fun getOpacity() = PixelFormat.TRANSLUCENT
}

/**
 * A single Liquid Glass capsule key with an elevation shadow, optical bevel, depth groove,
 * chromatic end-cap dispersion, and smooth luminous press feedback.
 */
class GlassKeyDrawable(
    private val dark: Boolean,
    private val blurred: Boolean,
    private val action: Boolean,
) : Drawable() {
    private val shader = LiquidGlass.keyShader()
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val rect = RectF()
    private val path = Path()
    private var press = 0f
    private var pressed = false
    private var animator: ValueAnimator? = null

    override fun isStateful() = true

    override fun onStateChange(state: IntArray): Boolean {
        val nowPressed = android.R.attr.state_pressed in state
        if (nowPressed == pressed) return false
        pressed = nowPressed
        animator?.cancel()
        animator = ValueAnimator.ofFloat(press, if (nowPressed) 1f else 0f).apply {
            duration = if (nowPressed) 85 else 210
            interpolator = DecelerateInterpolator()
            addUpdateListener {
                press = it.animatedValue as Float
                invalidateSelf()
            }
            start()
        }
        return true
    }

    override fun draw(canvas: Canvas) {
        val b = bounds
        if (b.isEmpty) return
        val density = android.content.res.Resources.getSystem().displayMetrics.density
        // Inset the visual glass capsule inside the touch bounds so its elevation shadow never clips.
        val insetX = 3f * density
        val insetTop = 3f * density
        val insetBottom = 7f * density
        val capW = (b.width() - insetX * 2f).coerceAtLeast(1f)
        val capH = (b.height() - insetTop - insetBottom).coerceAtLeast(1f)
        val cx = b.left + b.width() * 0.5f
        val cy = b.top + insetTop + capH * 0.5f

        if (Build.VERSION.SDK_INT >= 33 && shader != null) {
            shader.setFloatUniform("uCenter", cx, cy)
            shader.setFloatUniform("uSize", capW / density, capH / density)
            shader.setFloatUniform("uDensity", density)
            shader.setFloatUniform("uDark", if (dark) 1f else 0f)
            shader.setFloatUniform("uBlurred", if (blurred) 1f else 0f)
            shader.setFloatUniform("uAction", if (action) 1f else 0f)
            shader.setFloatUniform("uPress", press)
            paint.shader = shader
            canvas.drawRect(b, paint)
            paint.shader = null
            return
        }
        // Fallback for API 31-32.
        rect.set(cx - capW / 2f, cy - capH / 2f, cx + capW / 2f, cy + capH / 2f)
        val r = min(capW, capH) / 2f
        paint.style = Paint.Style.FILL
        paint.shader = LinearGradient(
            0f, rect.top, 0f, rect.bottom,
            if (action) intArrayOf(0x883276D8.toInt(), 0x661C54B2)
            else if (dark) intArrayOf(0x4D1E2636, 0x240A0E16, 0x3D1A2232)
            else intArrayOf(0xB3FFFFFF.toInt(), 0x66EDF3FA, 0xA0FFFFFF.toInt()),
            if (action) floatArrayOf(0f, 1f) else floatArrayOf(0f, 0.5f, 1f),
            Shader.TileMode.CLAMP,
        )
        canvas.drawRoundRect(rect, r, r, paint)
        canvas.save()
        path.reset()
        path.addRoundRect(rect, r, r, Path.Direction.CW)
        canvas.clipPath(path)
        paint.shader = LinearGradient(0f, rect.top, 0f, rect.top + rect.height() * 0.45f, if (dark) 0x26FFFFFF else 0x66FFFFFF, 0, Shader.TileMode.CLAMP)
        canvas.drawRect(rect, paint)
        canvas.restore()
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = density
        paint.shader = LinearGradient(
            rect.left, rect.top, rect.right, rect.bottom,
            if (dark) intArrayOf(0xB8E6F2FF.toInt(), 0x20FFFFFF, 0x66E6F2FF)
            else intArrayOf(0xF5FFFFFF.toInt(), 0x6675849E, 0xB3FFFFFF.toInt()),
            floatArrayOf(0f, 0.55f, 1f),
            Shader.TileMode.CLAMP,
        )
        rect.inset(density * 0.5f, density * 0.5f)
        canvas.drawRoundRect(rect, r - density * 0.5f, r - density * 0.5f, paint)
        paint.shader = null
    }

    override fun setAlpha(alpha: Int) {}
    override fun setColorFilter(colorFilter: ColorFilter?) {}

    @Deprecated("Unused by the framework since API 29")
    override fun getOpacity() = PixelFormat.TRANSLUCENT
}

/**
 * Renders the Liquid Glass microphone lens and morphing acoustic-bars pill in a single GPU shader
 * pass matching desktop `bars.wgsl`, with an API 31-32 Canvas fallback.
 */
class GlassPillRenderer(private val dark: Boolean, private val blurred: Boolean) {
    private val shader = LiquidGlass.pillShader()
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val barPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeCap = Paint.Cap.ROUND }
    private val rect = RectF()
    private val path = Path()
    val bars = FloatArray(LiquidGlass.MAX_BARS)

    val usesShader: Boolean get() = Build.VERSION.SDK_INT >= 33 && shader != null

    fun draw(
        canvas: Canvas,
        viewWidth: Float,
        viewHeight: Float,
        pillWidthPx: Float,
        pillHeightPx: Float,
        time: Float,
        voice: Float,
        processing: Float,
        press: Float,
        barsAlpha: Float,
        barCount: Int,
    ) {
        val density = android.content.res.Resources.getSystem().displayMetrics.density
        val cx = viewWidth * 0.5f
        val cy = viewHeight * 0.5f

        if (Build.VERSION.SDK_INT >= 33 && shader != null) {
            shader.setFloatUniform("uCenter", cx, cy)
            shader.setFloatUniform("uSize", pillWidthPx / density, pillHeightPx / density)
            shader.setFloatUniform("uDensity", density)
            shader.setFloatUniform("uDark", if (dark) 1f else 0f)
            shader.setFloatUniform("uBlurred", if (blurred) 1f else 0f)
            shader.setFloatUniform("uTime", time)
            shader.setFloatUniform("uVoice", voice)
            shader.setFloatUniform("uProcessing", processing)
            shader.setFloatUniform("uPress", press)
            shader.setFloatUniform("uBarsAlpha", barsAlpha)
            shader.setFloatUniform("uBarCount", barCount.coerceIn(1, LiquidGlass.MAX_BARS).toFloat())
            shader.setFloatUniform("uBars", bars)
            paint.shader = shader
            canvas.drawRect(0f, 0f, viewWidth, viewHeight, paint)
            paint.shader = null
            return
        }

        // Fallback for API 31-32.
        rect.set(cx - pillWidthPx / 2f, cy - pillHeightPx / 2f, cx + pillWidthPx / 2f, cy + pillHeightPx / 2f)
        val r = min(pillWidthPx, pillHeightPx) / 2f
        paint.style = Paint.Style.FILL
        paint.shader = LinearGradient(
            0f, rect.top, 0f, rect.bottom,
            if (dark) intArrayOf(0x521E2636, 0x26090D16, 0x421A2232)
            else intArrayOf(0xB8FFFFFF.toInt(), 0x66EEF4FB, 0xA6FFFFFF.toInt()),
            floatArrayOf(0f, 0.5f, 1f),
            Shader.TileMode.CLAMP,
        )
        canvas.drawRoundRect(rect, r, r, paint)

        canvas.save()
        path.reset()
        path.addRoundRect(rect, r, r, Path.Direction.CW)
        canvas.clipPath(path)
        paint.shader = LinearGradient(0f, rect.top, 0f, rect.top + rect.height() * 0.48f, if (dark) 0x28FFFFFF else 0x66FFFFFF, 0, Shader.TileMode.CLAMP)
        canvas.drawRect(rect, paint)
        val active = (voice + processing * 0.48f).coerceIn(0f, 1f) * barsAlpha
        if (active > 0.01f) {
            val strength = ((if (dark) 0.48f else 0.30f) * (0.12f + 0.88f * active) * 255).toInt().coerceIn(0, 255)
            val rad = (rect.width() * (0.34f + 0.22f * active)).coerceAtLeast(1f)
            paint.shader = RadialGradient(rect.centerX(), rect.bottom, rad, (strength shl 24) or 0x70C2FF, 0, Shader.TileMode.CLAMP)
            canvas.drawRect(rect, paint)
        }
        canvas.restore()

        paint.style = Paint.Style.STROKE
        paint.strokeWidth = density
        paint.shader = LinearGradient(
            rect.left, rect.top, rect.right, rect.bottom,
            if (dark) intArrayOf(0xC2E6F2FF.toInt(), 0x22FFFFFF, 0x70E6F2FF)
            else intArrayOf(0xF5FFFFFF.toInt(), 0x6675849E, 0xB8FFFFFF.toInt()),
            floatArrayOf(0f, 0.55f, 1f),
            Shader.TileMode.CLAMP,
        )
        rect.inset(density * 0.5f, density * 0.5f)
        canvas.drawRoundRect(rect, r - density * 0.5f, r - density * 0.5f, paint)
        paint.shader = null

        if (barsAlpha > 0.005f && barCount >= 1) {
            val half = pillHeightPx / 2f
            val barW = 2.40f * density
            val inset = (half * 0.86f).coerceIn(14f * density, 23f * density)
            val pitch = (pillWidthPx - 2f * inset - barW) / (barCount - 1).coerceAtLeast(1)
            val maxReach = (half - (half * 0.34f).coerceIn(6f * density, 10f * density) - barW / 2f).coerceAtLeast(barW * 0.5f)
            barPaint.strokeWidth = barW
            barPaint.color = if (dark) 0xFFFFFFFF.toInt() else 0xFF141A26.toInt()
            for (i in 0 until barCount.coerceAtMost(LiquidGlass.MAX_BARS)) {
                val amp = bars[i].coerceIn(0f, 1f)
                val x = cx - pillWidthPx / 2f + inset + barW / 2f + i * pitch
                val ry = maxReach * amp
                barPaint.alpha = (barsAlpha * (0.48f + 0.48f * amp.pow(0.52f)) * 255).toInt().coerceIn(0, 255)
                canvas.drawLine(x, cy - ry, x, cy + ry, barPaint)
            }
        }
    }
}
