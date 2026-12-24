package memoweave.ui.theme

import android.os.Build
import android.view.ViewParent
import android.view.Window
import android.view.WindowInsetsController
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat

// MemoWeave Precision Aero unified 织靛青 brand tokens (matching Desktop #3B66F5 + #0D9488)
// #2F5BE8 preserves vivid Indigo-Azure identity while guaranteeing >= 5.5:1 WCAG contrast with white text on OLED mobile
val BrandIndigo = Color(0xFF2F5BE8)
val BrandIndigoDark = Color(0xFF2145BA)
val BrandIndigoSoft = Color(0xFFE8EEFF)
val BrandIndigoBorder = Color(0xFFBFD0FF)

val WeaveTeal = Color(0xFF0D9488)
val WeaveTealSoft = Color(0xFFE6F7F5)
val WeaveTealBorder = Color(0xFF99E6DC)

// Kept as source-compatible aliases pointing to unified Precision Aero Indigo-Azure brand
val BrandTeal = BrandIndigo
val BrandTealDark = BrandIndigoDark
val BrandTealSoft = BrandIndigoSoft
val BrandTealBorder = BrandIndigoBorder

val BrandBlue = BrandIndigo
val BrandBlueDark = BrandIndigoDark
val BrandBlueSoft = BrandIndigoSoft
val BrandBlueBorder = BrandIndigoBorder

val SlateBackground = Color(0xFFEEF2F8)
val SurfacePure = Color(0xFFFFFFFF)
val SurfaceMuted = Color(0xFFF3F6FC)
val BorderHairline = Color(0xFFE0E7F4)
val TextPrimary = Color(0xFF0F172A)
val TextSecondary = Color(0xFF475569)
val TextMuted = Color(0xFF5B677B)

val LiveRed = Color(0xFFDC2626)
val LiveRedSurface = Color(0xFFFEF2F2)
val LiveRedBorder = Color(0xFFFECACA)

val PauseAmber = Color(0xFFD97706)
val PauseAmberSurface = Color(0xFFFFFBEB)
val PauseAmberBorder = Color(0xFFFDE68A)

val SuccessGreen = Color(0xFF0D9488)
val SuccessGreenSurface = Color(0xFFECFDF8)

@Immutable
data class MemoWeavePalette(
    val isDark: Boolean,
    val background: Color,
    val surface: Color,
    val surfaceElevated: Color,
    val surfaceMuted: Color,
    val border: Color,
    val textPrimary: Color,
    val textSecondary: Color,
    val textMuted: Color,
    val brand: Color,
    val onBrand: Color,
    val brandDark: Color,
    val brandSoft: Color,
    val brandBorder: Color,
    val weave: Color,
    val weaveSoft: Color,
    val weaveBorder: Color,
    val standbySurface: Color,
    val liveRed: Color,
    val liveRedSurface: Color,
    val liveRedBorder: Color,
    val amber: Color,
    val amberSurface: Color,
    val amberBorder: Color,
    val amberText: Color,
    val green: Color,
    val greenSurface: Color,
    val greenBorder: Color,
    val indigo: Color,
    val indigoSoft: Color,
    val violet: Color,
    val violetSoft: Color,
    val cyan: Color,
    val cyanSoft: Color,
    val disabledContainer: Color,
    val disabledContent: Color,
    val disabledBorder: Color,
    val futureDateText: Color,
    val userBubble: Color,
    val onUserBubble: Color,
    val assistantBubble: Color,
    val composerSurface: Color,
    val switchUncheckedTrack: Color,
    val greyDot: Color,
)

val LightMemoWeavePalette = MemoWeavePalette(
    isDark = false,
    background = SlateBackground,
    surface = SurfacePure,
    surfaceElevated = SurfacePure,
    surfaceMuted = SurfaceMuted,
    border = BorderHairline,
    textPrimary = TextPrimary,
    textSecondary = TextSecondary,
    textMuted = TextMuted,
    brand = BrandIndigo,
    onBrand = Color.White,
    brandDark = BrandIndigoDark,
    brandSoft = BrandIndigoSoft,
    brandBorder = BrandIndigoBorder,
    weave = WeaveTeal,
    weaveSoft = WeaveTealSoft,
    weaveBorder = WeaveTealBorder,
    standbySurface = Color(0xFFECF8F6),
    liveRed = LiveRed,
    liveRedSurface = LiveRedSurface,
    liveRedBorder = LiveRedBorder,
    amber = PauseAmber,
    amberSurface = PauseAmberSurface,
    amberBorder = PauseAmberBorder,
    amberText = Color(0xFF92400E),
    green = Color(0xFF0F766E),
    greenSurface = Color(0xFFECFDF8),
    greenBorder = Color(0xFFA7E8DC),
    indigo = Color(0xFF3730A3),
    indigoSoft = Color(0xFFEEF2FF),
    violet = Color(0xFF6D28D9),
    violetSoft = Color(0xFFF5F3FF),
    cyan = Color(0xFF0369A1),
    cyanSoft = Color(0xFFE0F2FE),
    disabledContainer = Color(0xFFE5EAF4),
    disabledContent = Color(0xFF475569),
    disabledBorder = Color(0xFFCBD5E4),
    futureDateText = Color(0xFF64748B),
    userBubble = BrandIndigo,
    onUserBubble = Color.White,
    assistantBubble = SurfacePure,
    composerSurface = SurfacePure,
    switchUncheckedTrack = Color(0xFFCBD5E1),
    greyDot = Color(0xFF64748B),
)

val DarkMemoWeavePalette = MemoWeavePalette(
    isDark = true,
    background = Color(0xFF0A0D16),
    surface = Color(0xFF131826),
    surfaceElevated = Color(0xFF1B2236),
    surfaceMuted = Color(0xFF171E30),
    border = Color(0xFF25304A),
    textPrimary = Color(0xFFF1F5F9),
    textSecondary = Color(0xFFA8B4CA),
    textMuted = Color(0xFF8B98B0),
    brand = Color(0xFF82A3FF),
    onBrand = Color(0xFF091330),
    brandDark = Color(0xFFAEC4FF),
    brandSoft = Color(0xFF1A2547),
    brandBorder = Color(0xFF334A8A),
    weave = Color(0xFF2DD4BF),
    weaveSoft = Color(0xFF0F2D2B),
    weaveBorder = Color(0xFF1F5D56),
    standbySurface = Color(0xFF0D2329),
    liveRed = Color(0xFFF87171),
    liveRedSurface = Color(0xFF311B24),
    liveRedBorder = Color(0xFF612B3B),
    amber = Color(0xFFF59E0B),
    amberSurface = Color(0xFF2C2214),
    amberBorder = Color(0xFF5B431B),
    amberText = Color(0xFFFDE68A),
    green = Color(0xFF2DD4BF),
    greenSurface = Color(0xFF0F2B28),
    greenBorder = Color(0xFF1F5A53),
    indigo = Color(0xFFA5B4FC),
    indigoSoft = Color(0xFF1B2242),
    violet = Color(0xFFC4B5FD),
    violetSoft = Color(0xFF261E44),
    cyan = Color(0xFF7DD3FC),
    cyanSoft = Color(0xFF12293C),
    disabledContainer = Color(0xFF1D2436),
    disabledContent = Color(0xFF9AA7BE),
    disabledBorder = Color(0xFF333F59),
    futureDateText = Color(0xFF9AA7BE),
    userBubble = Color(0xFF2F5BE8),
    onUserBubble = Color.White,
    assistantBubble = Color(0xFF131826),
    composerSurface = Color(0xFF192033),
    switchUncheckedTrack = Color(0xFF3B455E),
    greyDot = Color(0xFF8B98B0),
)

val LocalMemoWeaveColors = staticCompositionLocalOf { LightMemoWeavePalette }

object MemoWeaveTheme {
    val colors: MemoWeavePalette
        @Composable get() = LocalMemoWeaveColors.current
}

private val MemoWeaveLightColorScheme = lightColorScheme(
    primary = BrandIndigo,
    onPrimary = Color.White,
    primaryContainer = BrandIndigoSoft,
    onPrimaryContainer = BrandIndigoDark,
    secondary = WeaveTeal,
    onSecondary = Color.White,
    secondaryContainer = WeaveTealSoft,
    onSecondaryContainer = Color(0xFF0F5E58),
    tertiary = Color(0xFF6D28D9),
    onTertiary = Color.White,
    background = SlateBackground,
    onBackground = TextPrimary,
    surface = SurfacePure,
    onSurface = TextPrimary,
    surfaceVariant = SurfaceMuted,
    onSurfaceVariant = TextSecondary,
    surfaceContainerLowest = SurfacePure,
    surfaceContainerLow = Color(0xFFF6F8FC),
    surfaceContainer = SurfacePure,
    surfaceContainerHigh = SurfaceMuted,
    surfaceContainerHighest = Color(0xFFE0E7F4),
    outline = Color(0xFFC7D2E5),
    outlineVariant = BorderHairline,
    error = LiveRed,
    onError = Color.White,
    errorContainer = LiveRedSurface,
    onErrorContainer = Color(0xFF991B1B),
)

private val MemoWeaveDarkColorScheme = darkColorScheme(
    primary = Color(0xFF82A3FF),
    onPrimary = Color(0xFF091330),
    primaryContainer = Color(0xFF1A2547),
    onPrimaryContainer = Color(0xFFDCE6FF),
    secondary = Color(0xFF2DD4BF),
    onSecondary = Color(0xFF042F2E),
    secondaryContainer = Color(0xFF171E30),
    onSecondaryContainer = Color(0xFFE2E8F0),
    tertiary = Color(0xFFC4B5FD),
    onTertiary = Color(0xFF1E1B4B),
    background = Color(0xFF0A0D16),
    onBackground = Color(0xFFF1F5F9),
    surface = Color(0xFF131826),
    onSurface = Color(0xFFF1F5F9),
    surfaceVariant = Color(0xFF171E30),
    onSurfaceVariant = Color(0xFFA8B4CA),
    surfaceContainerLowest = Color(0xFF0A0D16),
    surfaceContainerLow = Color(0xFF101522),
    surfaceContainer = Color(0xFF131826),
    surfaceContainerHigh = Color(0xFF1B2236),
    surfaceContainerHighest = Color(0xFF242D47),
    outline = Color(0xFF33415E),
    outlineVariant = Color(0xFF25304A),
    error = Color(0xFFF87171),
    onError = Color(0xFF450A0A),
    errorContainer = Color(0xFF311B24),
    onErrorContainer = Color(0xFFFECACA),
)

private val MemoWeaveTypography = Typography(
    headlineLarge = TextStyle(fontSize = 26.sp, lineHeight = 32.sp, fontWeight = FontWeight.SemiBold),
    headlineMedium = TextStyle(fontSize = 22.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold),
    titleLarge = TextStyle(fontSize = 18.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold),
    titleMedium = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.Medium),
    bodyLarge = TextStyle(fontSize = 15.sp, lineHeight = 22.sp),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 17.sp),
    labelLarge = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium),
    labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium),
    labelSmall = TextStyle(fontSize = 11.sp, lineHeight = 14.sp, fontWeight = FontWeight.Medium),
)

@Composable
fun MemoWeaveTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val palette = if (darkTheme) DarkMemoWeavePalette else LightMemoWeavePalette
    val colorScheme = if (darkTheme) MemoWeaveDarkColorScheme else MemoWeaveLightColorScheme
    CompositionLocalProvider(LocalMemoWeaveColors provides palette) {
        MaterialTheme(
            colorScheme = colorScheme,
            typography = MemoWeaveTypography,
            content = content,
        )
    }
}

/**
 * Keeps status bar and navigation bar icon contrast synchronized with MemoWeave's effective
 * in-app theme inside separate Dialog / ModalBottomSheet windows (even when Android OS is in Light Mode).
 */
@Composable
fun SyncDialogSystemBars(darkTheme: Boolean) {
    val view = LocalView.current
    fun apply() {
        var current: Any? = view.parent
        var dialogWindow: Window? = null
        while (current != null && dialogWindow == null) {
            if (current is DialogWindowProvider) {
                dialogWindow = current.window
            }
            current = (current as? ViewParent)?.parent
        }
        val window = dialogWindow ?: return
        val controller = WindowCompat.getInsetsController(window, window.decorView)
        controller.isAppearanceLightStatusBars = !darkTheme
        controller.isAppearanceLightNavigationBars = !darkTheme
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
                WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            val appearance = if (darkTheme) 0 else mask
            window.insetsController?.setSystemBarsAppearance(appearance, mask)
        }
    }
    SideEffect {
        apply()
    }
    DisposableEffect(view, darkTheme) {
        apply()
        val posted = Runnable { apply() }
        view.post(posted)
        onDispose { view.removeCallbacks(posted) }
    }
}
