package io.github.kopenkinda.blah

import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Resources
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable

/** How the keyboard looks. Each is a full set of colors and materials for the same layout. */
enum class Appearance(val title: String, val description: String) {
    Android("Android", "Material You, in your wallpaper's colors"),
    OneUi("One UI", "Flat and rounded, like Samsung's keyboard"),
    Glass("Liquid Glass", "Optical glass over the app behind it"),
}

val Int.dp: Int get() = (this * Resources.getSystem().displayMetrics.density).toInt()

enum class Key { Letter, Function, Action }

/**
 * The colors and materials of one appearance, in the system's light or dark mode. `blurred`
 * says whether the app behind is frosted, so glass can stay clear; otherwise it deepens slightly.
 */
class Skin(private val context: Context, val appearance: Appearance, val blurred: Boolean) {
    val dark = context.resources.configuration.isNightModeActive
    val glass = appearance == Appearance.Glass

    private fun pick(light: Int, dark: Int) = if (this.dark) dark else light
    private fun system(light: Int, dark: Int) = context.getColor(pick(light, dark))

    private val keyColor: Int
    private val functionColor: Int
    private val actionColor: Int
    val background: Int
    val icon: Int
    val actionIcon: Int
    val status: Int

    /** The voice button's fill, and the microphone and bars drawn on it. */
    val mic: Int
    val onMic: Int
    val radius = 14.dp.toFloat()

    init {
        when (appearance) {
            Appearance.Android -> {
                background = system(android.R.color.system_neutral1_100, android.R.color.system_neutral1_900)
                keyColor = system(android.R.color.system_neutral1_10, android.R.color.system_neutral1_800)
                functionColor = system(android.R.color.system_accent2_100, android.R.color.system_accent2_700)
                actionColor = system(android.R.color.system_accent1_100, android.R.color.system_accent1_700)
                icon = system(android.R.color.system_neutral1_900, android.R.color.system_neutral1_50)
                actionIcon = system(android.R.color.system_accent1_900, android.R.color.system_accent1_100)
                status = system(android.R.color.system_neutral2_700, android.R.color.system_neutral2_200)
                mic = system(android.R.color.system_accent1_600, android.R.color.system_accent1_200)
                onMic = system(android.R.color.system_accent1_0, android.R.color.system_accent1_800)
            }
            Appearance.OneUi -> {
                background = pick(0xFFF0F1F4.toInt(), 0xFF161618.toInt())
                keyColor = pick(0xFFFFFFFF.toInt(), 0xFF2C2C30.toInt())
                functionColor = pick(0xFFDCDEE3.toInt(), 0xFF3C3D42.toInt())
                actionColor = functionColor
                icon = pick(0xFF1B1C1F.toInt(), 0xFFF2F2F4.toInt())
                actionIcon = icon
                status = pick(0xFF73767E.toInt(), 0xFF9B9EA6.toInt())
                mic = pick(0xFF0A7CFF.toInt(), 0xFF3E91FF.toInt())
                onMic = 0xFFFFFFFF.toInt()
            }
            Appearance.Glass -> {
                background = 0
                keyColor = 0
                functionColor = 0
                actionColor = 0
                icon = pick(0xFF141822.toInt(), 0xFFF5F8FF.toInt())
                actionIcon = 0xFFFFFFFF.toInt()
                status = pick(0xFF3A4150.toInt(), 0xCCEEF3FF.toInt())
                mic = 0
                onMic = icon
            }
        }
    }

    fun keyboard(): Drawable {
        if (!glass) return ColorDrawable(background)
        return GlassTrayDrawable(dark, blurred)
    }

    fun key(kind: Key): Drawable {
        if (glass) {
            return GlassKeyDrawable(dark, blurred, action = kind == Key.Action)
        }
        val body = GradientDrawable().apply {
            cornerRadius = radius
            setColor(
                when (kind) {
                    Key.Letter -> keyColor
                    Key.Function -> functionColor
                    Key.Action -> actionColor
                },
            )
        }
        return RippleDrawable(ColorStateList.valueOf(icon and 0x00FFFFFF or 0x29000000), body, null)
    }
}
