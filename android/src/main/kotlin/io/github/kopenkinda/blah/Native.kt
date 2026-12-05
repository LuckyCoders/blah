package io.github.kopenkinda.blah

import android.content.Context
import org.json.JSONArray

/** Blah's speech engine and model downloads, from the Rust half in android/rust. */
object Native {
    init {
        System.loadLibrary("blah")
    }

    /** Sets the folder models are stored in. Later calls are ignored. */
    external fun init(folder: String)

    external fun catalog(): String

    /** Blocks until the pack is downloaded. Returns null, or the error. */
    external fun download(id: String, listener: Progress): String?

    external fun delete(id: String)

    /** Returns null, or the error. Quick when the pack is already loaded. */
    external fun load(id: String): String?

    /** Starts a recording with the loaded pack. Returns 0 when none is loaded. */
    external fun start(languages: Array<String>): Long

    /** Returns the words so far when they changed, or null. */
    external fun push(recording: Long, pcm: FloatArray, count: Int): String?

    /** Ends the recording and returns its transcript. */
    external fun finish(recording: Long): String

    fun interface Progress {
        /** Hears a fraction from 0 to 1. Returns false to cancel. */
        fun update(fraction: Float): Boolean
    }

    fun packs(): List<Pack> {
        val packs = JSONArray(catalog())
        return List(packs.length()) { index ->
            val pack = packs.getJSONObject(index)
            val languages = pack.getJSONArray("languages")
            Pack(
                id = pack.getString("id"),
                name = pack.getString("name"),
                bytes = pack.getLong("bytes"),
                installed = pack.getBoolean("installed"),
                languages = List(languages.length()) { languages.getJSONArray(it).let { language -> language.getString(0) to language.getString(1) } },
                defaultLanguage = pack.getString("defaultLanguage"),
            )
        }
    }
}

class Pack(
    val id: String,
    val name: String,
    val bytes: Long,
    val installed: Boolean,
    /** Codes, with the name shown for each. */
    val languages: List<Pair<String, String>>,
    val defaultLanguage: String,
)

/** The pack the keyboard uses, and the languages checked in it. */
class Choice(context: Context) {
    private val prefs = context.getSharedPreferences("blah", Context.MODE_PRIVATE)

    /** Null until a pack is downloaded. Only set to an installed pack. */
    val pack: String? get() = prefs.getString("pack", null)

    var languages: Set<String>
        get() = prefs.getStringSet("languages", null).orEmpty()
        set(value) = prefs.edit().putStringSet("languages", value).apply()

    var appearance: Appearance
        get() = Appearance.entries.find { it.name == prefs.getString("appearance", null) } ?: Appearance.Android
        set(value) = prefs.edit().putString("appearance", value.name).apply()

    fun use(pack: Pack?) {
        prefs.edit().putString("pack", pack?.id).putStringSet("languages", setOfNotNull(pack?.defaultLanguage)).apply()
    }
}
