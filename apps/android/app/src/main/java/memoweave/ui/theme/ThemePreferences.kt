package memoweave.ui.theme

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class AppThemeMode(val wireValue: String, val label: String) {
    SYSTEM("system", "跟随系统"),
    LIGHT("light", "浅色模式"),
    DARK("dark", "深色模式");

    companion object {
        fun fromWire(value: String?): AppThemeMode = when (value?.lowercase()) {
            "light" -> LIGHT
            "dark" -> DARK
            else -> SYSTEM
        }
    }
}

fun resolveDarkTheme(mode: AppThemeMode, systemDark: Boolean): Boolean = when (mode) {
    AppThemeMode.SYSTEM -> systemDark
    AppThemeMode.LIGHT -> false
    AppThemeMode.DARK -> true
}

object AppThemeController {
    private const val PREFS_NAME = "app-theme"
    private const val KEY_MODE = "theme_mode"

    private val mutableMode = MutableStateFlow(AppThemeMode.SYSTEM)
    val mode = mutableMode.asStateFlow()

    @Volatile
    private var initialized = false

    fun load(context: Context): AppThemeMode {
        val stored = context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_MODE, AppThemeMode.SYSTEM.wireValue)
        val parsed = AppThemeMode.fromWire(stored)
        mutableMode.value = parsed
        initialized = true
        return parsed
    }

    fun ensureLoaded(context: Context) {
        if (!initialized) load(context)
    }

    fun setMode(context: Context, next: AppThemeMode) {
        mutableMode.value = next
        initialized = true
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_MODE, next.wireValue)
            .apply()
    }
}
