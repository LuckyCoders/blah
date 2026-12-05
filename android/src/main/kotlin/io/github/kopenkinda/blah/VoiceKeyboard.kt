package io.github.kopenkinda.blah

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.inputmethodservice.InputMethodService
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import kotlin.concurrent.thread
import kotlin.math.sqrt

/**
 * The voice keyboard. Tap the microphone to start and again to finish, or hold it and let go.
 * The words appear underlined in the text field as they are heard, and settle when finished.
 */
class VoiceKeyboard : InputMethodService() {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var keyboard: KeyboardView
    private var listening: Listening? = null
    private var pressedAt = 0L

    /** Whether the press on the microphone started the recording, so letting go may end it. */
    private var pressStarted = false

    override fun onCreate() {
        super.onCreate()
        Native.init(filesDir.path)
    }

    override fun onCreateInputView(): View {
        val appearance = Choice(this).appearance
        // Glass frosts the app behind the keyboard, where the system allows it. Battery Saver
        // and some phones turn blur off, and the glass deepens slightly to stay readable.
        val blurred = appearance == Appearance.Glass && getSystemService(WindowManager::class.java).isCrossWindowBlurEnabled
        window.window?.let { win ->
            if (appearance == Appearance.Glass) {
                val topRadius = LiquidGlass.TRAY_RADIUS_DP * resources.displayMetrics.density
                win.setBackgroundDrawable(if (blurred) RoundedTopWindowDrawable(topRadius) else ColorDrawable(Color.TRANSPARENT))
                win.setBackgroundBlurRadius(if (blurred) LiquidGlass.BLUR_RADIUS_DP.dp else 0)
                @Suppress("DEPRECATION")
                win.navigationBarColor = Color.TRANSPARENT
                win.isNavigationBarContrastEnforced = false
            } else {
                win.setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
                win.setBackgroundBlurRadius(0)
                win.isNavigationBarContrastEnforced = true
            }
        }
        keyboard = KeyboardView(this, appearance, blurred)
        keyboard.voice.apply {
            setOnTouchListener { view, event ->
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        if (!hit(event.x, event.y)) return@setOnTouchListener false
                        view.isPressed = true
                        pressMic()
                    }
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                        view.isPressed = false
                        releaseMic()
                    }
                }
                true
            }
            // Screen readers click instead of touching.
            setOnClickListener {
                pressMic()
                pressStarted = false
            }
        }
        val deleting = object : Runnable {
            override fun run() {
                sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
                main.postDelayed(this, 50)
            }
        }
        keyboard.switcher.setOnClickListener { if (!switchToPreviousInputMethod()) showPicker() }
        keyboard.switcher.setOnLongClickListener {
            showPicker()
            true
        }
        keyboard.space.setOnClickListener { currentInputConnection?.commitText(" ", 1) }
        keyboard.delete.setOnTouchListener { view, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    view.isPressed = true
                    sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
                    main.postDelayed(deleting, 400)
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    view.isPressed = false
                    main.removeCallbacks(deleting)
                }
            }
            true
        }
        keyboard.delete.setOnClickListener { sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL) }
        keyboard.enter.setOnClickListener { if (!sendDefaultEditorAction(true)) sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER) }
        return keyboard
    }

    private fun showPicker() = getSystemService(InputMethodManager::class.java).showInputMethodPicker()

    // Android hides soft keyboards while a hardware one is attached, but speaking still helps then.
    override fun onEvaluateInputViewShown() = true

    override fun onStartInputView(info: EditorInfo, restarting: Boolean) {
        // The appearance may have changed in Settings since the keyboard was last built.
        if (keyboard.appearance != Choice(this).appearance) setInputView(onCreateInputView())
        showIdle()
        // Load the pack now, so the first word is not kept waiting.
        Choice(this).pack?.let { thread { Native.load(it) } }
    }

    override fun onFinishInputView(finishing: Boolean) {
        // The words heard so far stay in the field they were spoken into.
        cancel()
        currentInputConnection?.finishComposingText()
    }

    /** What stops the microphone from working, or null when it can. */
    private fun blocker() = when {
        checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED -> "Tap to allow the microphone in Blah"
        Choice(this).pack == null -> "Tap to download a model in Blah"
        else -> null
    }

    private fun showIdle(message: String? = null) {
        keyboard.status.text = blocker() ?: message ?: "Tap or hold to speak"
        keyboard.voice.listening = false
        keyboard.voice.level = 0f
        keyboard.voice.contentDescription = "Dictate"
    }

    private fun pressMic() {
        val current = listening
        pressStarted = false
        if (current != null) {
            if (!current.stopping) finish(current)
            return
        }
        if (blocker() != null) {
            startActivity(Intent(this, SettingsActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        }
        keyboard.voice.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        pressStarted = true
        pressedAt = SystemClock.uptimeMillis()
        val before = currentInputConnection?.getTextBeforeCursor(1, 0)
        listening = Listening(if (before.isNullOrEmpty() || before.last().isWhitespace()) "" else " ").also { it.start() }
        keyboard.status.text = "Listening"
        keyboard.voice.listening = true
        keyboard.voice.contentDescription = "Finish"
    }

    private fun releaseMic() {
        val current = listening ?: return
        if (!pressStarted || current.stopping) return
        // A long press was held to talk. A short one was a tap, which keeps listening.
        if (SystemClock.uptimeMillis() - pressedAt > 400) finish(current) else keyboard.status.text = "Listening. Tap to finish."
        pressStarted = false
    }

    private fun finish(current: Listening) {
        current.stopping = true
        keyboard.status.text = "Finishing"
        keyboard.voice.working = true
    }

    private fun cancel() {
        listening?.stopping = true
        listening = null
    }

    /** One recording, on its own thread. Its results only count while it is still `listening`. */
    private inner class Listening(private val space: String) : Thread("Blah recording") {
        @Volatile var stopping = false

        override fun run() {
            val pack = Choice(this@VoiceKeyboard).pack ?: return
            val record = try {
                AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, 16_000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_FLOAT, 16_000 * 4 * 2)
            } catch (error: SecurityException) {
                done(null, "The microphone is not allowed")
                return
            }
            // Recording starts before the pack loads, so the first words are kept in the buffer.
            record.startRecording()
            try {
                Native.load(pack)?.let {
                    done(null, it)
                    return
                }
                val languages = Choice(this@VoiceKeyboard).languages
                val recording = Native.start(languages.toTypedArray())
                val block = FloatArray(1_600)
                while (!stopping) {
                    val count = record.read(block, 0, block.size, AudioRecord.READ_BLOCKING)
                    if (count <= 0) break
                    var power = 0f
                    for (index in 0 until count) power += block[index] * block[index]
                    // The desktop app's level scale, which the bars are tuned for.
                    val level = (sqrt(power / count) * 8f).coerceAtMost(1f)
                    val words = Native.push(recording, block, count)
                    main.post {
                        if (listening !== this || stopping) return@post
                        keyboard.voice.level = level
                        if (words != null) currentInputConnection?.setComposingText(space + words, 1)
                    }
                }
                done(Native.finish(recording), null)
            } finally {
                record.stop()
                record.release()
            }
        }

        private fun done(text: String?, error: String?) = main.post {
            if (listening !== this) return@post
            listening = null
            currentInputConnection?.commitText(if (text.isNullOrEmpty()) "" else space + text, 1)
            showIdle(error)
        }
    }
}
