package io.github.kopenkinda.blah

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.RenderEffect
import android.graphics.Shader
import android.graphics.Typeface
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.SpannableStringBuilder
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import java.util.concurrent.ConcurrentHashMap
import kotlin.concurrent.thread

/** Setup, a field to try the keyboard in, its appearance, and the models. */
class SettingsActivity : Activity() {
    private lateinit var setup: LinearLayout
    private lateinit var models: LinearLayout
    private val ink by lazy { obtainStyledAttributes(intArrayOf(android.R.attr.textColorPrimary)).run { getColor(0, 0).also { recycle() } } }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        Native.init(filesDir.path)
        // The page has its own title.
        actionBar?.hide()
        setup = column()
        models = column()
        setContentView(ScrollView(this).apply {
            fitsSystemWindows = true
            // The page scrolls on under the keyboard, so Liquid Glass has something to frost here.
            clipToPadding = false
            addView(column().apply {
                setPadding(20.dp, 24.dp, 20.dp, 24.dp)
                addView(text("Blah", 32f, bold = true))
                addView(text("Voice typing that runs on your phone. Nothing you say leaves it.", 15f, faint = true))
                addView(setup)
                // Outside `setup`, which is redrawn, so typing here is not interrupted.
                addView(EditText(context).apply { hint = "Try it here" })
                addView(appearance())
                addView(models)
            })
        })
    }

    override fun onResume() {
        super.onResume()
        Downloads.changed = ::render
        render()
    }

    override fun onPause() {
        super.onPause()
        Downloads.changed = null
    }

    // The keyboard picker is a dialog, so choosing in it only moves the focus back.
    override fun onWindowFocusChanged(focused: Boolean) {
        if (focused) render()
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, results: IntArray) = render()

    private fun render() {
        val imm = getSystemService(InputMethodManager::class.java)
        val allowed = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        val enabled = imm.enabledInputMethodList.any { it.packageName == packageName }
        val current = Settings.Secure.getString(contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD).orEmpty().startsWith("$packageName/")
        setup.removeAllViews()
        setup.addView(heading("Set up"))
        setup.addView(step("1. Allow the microphone", allowed, "Allow") { requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 0) })
        setup.addView(step("2. Turn on the Blah keyboard", enabled, "Turn on") { startActivity(android.content.Intent(Settings.ACTION_INPUT_METHOD_SETTINGS)) })
        setup.addView(step("3. Switch to it", current, "Switch") { imm.showInputMethodPicker() })

        val choice = Choice(this)
        models.removeAllViews()
        models.addView(heading("Models"))
        models.addView(text("Each model knows a few related languages. Download the one with yours.", 14f, faint = true))
        for (pack in Native.packs()) {
            val inUse = pack.id == choice.pack
            models.addView(row(column().apply {
                addView(text(pack.name, 16f, bold = true))
                addView(text("${pack.languages.joinToString { it.second }} · ${pack.bytes / 1_000_000} MB", 13f, faint = true))
                Downloads.progress[pack.id]?.let { fraction ->
                    addView(ProgressBar(context, null, android.R.attr.progressBarStyleHorizontal).apply { progress = (fraction * 100).toInt() })
                }
            }, buttons = when {
                pack.id in Downloads.progress -> listOf(button("Cancel") { Downloads.cancelled += pack.id })
                !pack.installed -> listOf(button("Download") { Downloads.start(applicationContext, pack) })
                else -> listOfNotNull(
                    if (inUse) null else button("Use") { choice.use(pack); render() },
                    button("Delete") {
                        Native.delete(pack.id)
                        if (inUse) choice.use(Native.packs().firstOrNull { it.installed })
                        render()
                    },
                )
            }))
            if (inUse && pack.languages.size > 1) models.addView(languages(pack, choice))
        }
    }

    /** The three looks, with a live preview of the chosen one. Built once, so the preview keeps playing. */
    private fun appearance() = column().apply {
        val choice = Choice(context)
        val preview = FrameLayout(context).apply {
            clipToOutline = true
            outlineProvider = object : ViewOutlineProvider() {
                override fun getOutline(view: View, outline: Outline) = outline.setRoundRect(0, 0, view.width, view.height, 20.dp.toFloat())
            }
        }
        fun show() {
            preview.removeAllViews()
            val glass = choice.appearance == Appearance.Glass
            if (glass) {
                val topPeek = 22.dp
                // Sharp scene behind, plus a top-rounded frosted sheet matching the real window blur.
                preview.addView(Backdrop(context, blurred = false), FrameLayout.LayoutParams(-1, -1))
                val sheet = FrameLayout(context).apply {
                    clipToOutline = true
                    outlineProvider = object : ViewOutlineProvider() {
                        override fun getOutline(view: View, outline: Outline) {
                            val r = LiquidGlass.TRAY_RADIUS_DP * resources.displayMetrics.density
                            outline.setRoundRect(0, 0, view.width, view.height + r.toInt(), r)
                        }
                    }
                    addView(Backdrop(context, blurred = true, offsetY = -topPeek.toFloat()), FrameLayout.LayoutParams(-1, -1))
                    addView(
                        KeyboardView(context, choice.appearance, blurred = true).apply {
                            status.text = "Tap or hold to speak"
                            voice.pretend = true
                        },
                        FrameLayout.LayoutParams(-1, -2),
                    )
                }
                preview.addView(sheet, FrameLayout.LayoutParams(-1, -2).apply { topMargin = topPeek })
            } else {
                preview.addView(
                    KeyboardView(context, choice.appearance, blurred = false).apply {
                        status.text = "Tap or hold to speak"
                        voice.pretend = true
                    },
                )
            }
        }
        addView(heading("Appearance"))
        addView(RadioGroup(context).apply {
            for (look in Appearance.entries) {
                addView(RadioButton(context).apply {
                    id = View.generateViewId()
                    text = SpannableStringBuilder(look.title).append("\n").append(look.description, ForegroundColorSpan(ink and 0x00FFFFFF or 0xB3000000.toInt()), 0).apply {
                        setSpan(RelativeSizeSpan(0.85f), look.title.length + 1, length, 0)
                    }
                    textSize = 16f
                    setTextColor(ink)
                    setPadding(8.dp, 8.dp, 0, 8.dp)
                    isChecked = look == choice.appearance
                    setOnClickListener {
                        choice.appearance = look
                        show()
                    }
                })
            }
        })
        addView(preview, LinearLayout.LayoutParams(-1, -2).apply { topMargin = 8.dp })
        show()
    }

    /** The languages to listen for in the pack in use. At least one stays checked. */
    private fun languages(pack: Pack, choice: Choice) = column().apply {
        setPadding(12.dp, 0, 0, 8.dp)
        addView(text("Check only the languages you speak. Each one adds work, and close ones can be confused.", 13f, faint = true))
        for ((code, name) in pack.languages) {
            addView(CheckBox(context).apply {
                text = name
                isChecked = code in choice.languages
                setOnCheckedChangeListener { box, checked ->
                    val chosen = if (checked) choice.languages + code else choice.languages - code
                    if (chosen.isEmpty()) box.isChecked = true else choice.languages = chosen
                }
            })
        }
    }

    private fun step(label: String, done: Boolean, action: String, run: () -> Unit) =
        row(text(label, 16f), listOf(if (done) text("Done", 15f, faint = true) else button(action, run)))

    private fun row(content: View, buttons: List<View>) = LinearLayout(this).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(0, 8.dp, 0, 8.dp)
        addView(content, LinearLayout.LayoutParams(0, -2, 1f))
        buttons.forEach { addView(it) }
    }

    private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }

    private fun heading(label: String) = text(label, 20f, bold = true).apply { setPadding(0, 28.dp, 0, 4.dp) }

    private fun text(label: String, size: Float, bold: Boolean = false, faint: Boolean = false) = TextView(this).apply {
        text = label
        textSize = size
        setTextColor(ink)
        if (bold) typeface = Typeface.DEFAULT_BOLD
        if (faint) alpha = 0.7f
    }

    private fun button(label: String, run: () -> Unit) = Button(this, null, 0, android.R.style.Widget_DeviceDefault_Button_Borderless_Colored).apply {
        text = label
        setOnClickListener { run() }
    }
}

/** Stands in for an app behind the keyboard, so the glass preview has real color and shapes to frost. */
private class Backdrop(context: Context, blurred: Boolean, private val offsetY: Float = 0f) : View(context) {
    private val dark = context.resources.configuration.isNightModeActive
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val cardRect = RectF()

    init {
        if (blurred) {
            val radius = LiquidGlass.BLUR_RADIUS_DP * resources.displayMetrics.density
            setRenderEffect(RenderEffect.createBlurEffect(radius, radius, Shader.TileMode.CLAMP))
        }
    }

    override fun onDraw(canvas: Canvas) {
        val w = width.toFloat()
        val h = height.toFloat() - offsetY
        if (w <= 0f || h <= 0f) return
        canvas.save()
        canvas.translate(0f, offsetY)

        // Rich wallpaper-like gradient base.
        paint.shader = LinearGradient(
            0f, 0f, w, h,
            if (dark) intArrayOf(0xFF0E1B36.toInt(), 0xFF1D1838.toInt(), 0xFF0B222C.toInt())
            else intArrayOf(0xFFDCEBFF.toInt(), 0xFFEEDDFF.toInt(), 0xFFD9F5F0.toInt()),
            floatArrayOf(0f, 0.52f, 1f),
            Shader.TileMode.CLAMP,
        )
        canvas.drawRect(0f, 0f, w, h, paint)

        // Luminous ambient color pools so optical glass edges have depth and contrast.
        val orbs = if (dark) {
            listOf(
                Triple(0.18f to 0.28f, 0.55f, 0xCC2C74F6.toInt()),
                Triple(0.82f to 0.24f, 0.50f, 0xCC9846E8.toInt()),
                Triple(0.54f to 0.86f, 0.52f, 0xCC1BB8A6.toInt()),
            )
        } else {
            listOf(
                Triple(0.18f to 0.28f, 0.55f, 0xCC5EA3FF.toInt()),
                Triple(0.82f to 0.24f, 0.50f, 0xCCB67BFF.toInt()),
                Triple(0.54f to 0.86f, 0.52f, 0xCC4ADBC8.toInt()),
            )
        }
        for ((pos, size, color) in orbs) {
            val cx = w * pos.first
            val cy = h * pos.second
            val rad = h * size
            paint.shader = RadialGradient(cx, cy, rad, color, color and 0x00FFFFFF, Shader.TileMode.CLAMP)
            canvas.drawCircle(cx, cy, rad, paint)
        }

        // Subtle mock message cards behind the glass to demonstrate real frosted diffusion.
        paint.shader = null
        paint.color = if (dark) 0x38FFFFFF else 0x80FFFFFF.toInt()
        cardRect.set(w * 0.08f, h * 0.14f, w * 0.62f, h * 0.34f)
        canvas.drawRoundRect(cardRect, 18.dp.toFloat(), 18.dp.toFloat(), paint)
        paint.color = if (dark) 0x44408CFF else 0x885A98FF.toInt()
        cardRect.set(w * 0.36f, h * 0.44f, w * 0.92f, h * 0.68f)
        canvas.drawRoundRect(cardRect, 18.dp.toFloat(), 18.dp.toFloat(), paint)
        canvas.restore()
    }
}

/** Downloads outlive the screen that started them, so leaving and coming back shows their progress. */
object Downloads {
    private val main = Handler(Looper.getMainLooper())
    val progress: MutableMap<String, Float> = ConcurrentHashMap()
    val cancelled: MutableSet<String> = ConcurrentHashMap.newKeySet()

    /** Redraws the screen that is showing, if any. Main thread only. */
    var changed: (() -> Unit)? = null

    fun start(context: Context, pack: Pack) {
        progress[pack.id] = 0f
        changed?.invoke()
        thread {
            var shown = 0
            val error = Native.download(pack.id) { fraction ->
                progress[pack.id] = fraction
                // Redraw for each whole percent, not for every block read.
                if ((fraction * 100).toInt() != shown) {
                    shown = (fraction * 100).toInt()
                    main.post { changed?.invoke() }
                }
                pack.id !in cancelled
            }
            main.post {
                progress.remove(pack.id)
                val wasCancelled = cancelled.remove(pack.id)
                when {
                    error == null -> if (Choice(context).pack == null) Choice(context).use(pack)
                    !wasCancelled -> Toast.makeText(context, error, Toast.LENGTH_LONG).show()
                }
                changed?.invoke()
            }
        }
    }
}
