package social.treeline.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import social.treeline.app.R
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

/**
 * The three themes, the same as the desktop app. Each colour has one job:
 * green = the brand (each theme has its own main-button colour, `action`), maple = live (recording, holding the
 * floor), amber = warnings, teal = the mesh (people nearby, links).
 */
data class Palette(
    val id: String,
    val light: Boolean,
    val ground: Color,
    val panel: Color,
    val surface: Color,
    val raised: Color,
    val line: Color,
    val line3: Color,
    val text: Color,
    val soft: Color,
    val muted: Color,
    val green: Color,
    val greenInk: Color,
    val greenDark: Color,
    val greenTint: Color,
    val maple: Color,
    val mapleText: Color,
    val mapleTint: Color,
    val amber: Color,
    val warnBg: Color,
    val warnLine: Color,
    val warnText: Color,
    val teal: Color,
    val tree: Color,
    val avatars: List<Pair<Color, Color>>,
    /** The main button (Post, Send, Check): green, maple red or aurora green. */
    val action: Color,
    val onAction: Color,
    /** A selected chip. */
    val chipOn: Color,
    val onChipOn: Color,
    /** An opaque surface for dialogs and menus (cards may be see-through). */
    val solid: Color,
    /** Headings and names: amber in Autumn, spruce in Winter, aurora green in Northern Lights. */
    val heading: Color,
)


val Autumn = Palette(
    id = "autumn", light = false,
    ground = Color(0xFF0D100D), panel = Color(0xCC14130F), surface = Color(0x991E1C17), raised = Color(0x1AE28C46),
    line = Color(0x14F0C896), line3 = Color(0x38F0C896),
    text = Color(0xFFF4DFC0), soft = Color(0xFFE3C39C), muted = Color(0xFFBC9B78),
    green = Color(0xFF7FC796), greenInk = Color(0xFF0B140F), greenDark = Color(0xFF1F3528), greenTint = Color(0xFF15231B),
    maple = Color(0xFFCC3B2B), mapleText = Color(0xFFF4806A), mapleTint = Color(0xFF3A1F19),
    amber = Color(0xFFE8B04B), warnBg = Color(0xFF2A2112), warnLine = Color(0xFF5A4520), warnText = Color(0xFFF3D9A4),
    teal = Color(0xFFE3B04E), tree = Color(0xFF1E3327),
    avatars = listOf(
        Color(0xFF3A231C) to Color(0xFFF4B29E), Color(0xFF2E2A1C) to Color(0xFFE9CF8E), Color(0xFF1F3528) to Color(0xFF9FDDB5),
        Color(0xFF352838) to Color(0xFFD7B4DD), Color(0xFF3A2A24) to Color(0xFFF0C08A),
    ),
    action = Color(0xFFD4522B), onAction = Color(0xFFFFFFFF),
    chipOn = Color(0xFFF2E4CC), onChipOn = Color(0xFF1C140D),
    solid = Color(0xFF1E1B16), heading = Color(0xFFF2B45E),
)

val Winter = Palette(
    id = "winter", light = true,
    ground = Color(0xFFF5F7F9), panel = Color(0xFFFAFBFC), surface = Color(0xFFFFFFFF), raised = Color(0xFFEEF2F5),
    line = Color(0xFFE1E6EB), line3 = Color(0xFFB8C2CB),
    text = Color(0xFF132A3D), soft = Color(0xFF2E4A60), muted = Color(0xFF536B7E),
    green = Color(0xFF1D6A46), greenInk = Color(0xFFFFFFFF), greenDark = Color(0xFFDFEEE5), greenTint = Color(0xFFEAF4EE),
    maple = Color(0xFFB3202A), mapleText = Color(0xFFA31C25), mapleTint = Color(0xFFF6DADC),
    amber = Color(0xFF8A5A00), warnBg = Color(0xFFFFF4DE), warnLine = Color(0xFFE8CF94), warnText = Color(0xFF5E3D00),
    teal = Color(0xFF4F6B86), tree = Color(0xFF2F5A43),
    avatars = listOf(
        Color(0xFFF6DADC) to Color(0xFF8E1A22), Color(0xFFE3E8ED) to Color(0xFF2E3B4A), Color(0xFFDFEEE5) to Color(0xFF1D6A46),
        Color(0xFFE9E4F0) to Color(0xFF4A3A66), Color(0xFFF3E6D8) to Color(0xFF6B4219),
    ),
    action = Color(0xFFB3202A), onAction = Color(0xFFFFFFFF),
    chipOn = Color(0xFF1E2833), onChipOn = Color(0xFFFFFFFF),
    solid = Color(0xFFFFFFFF), heading = Color(0xFF1C4A35),
)

val Northern = Palette(
    id = "northern", light = false,
    ground = Color(0xFF060A0F), panel = Color(0xCC0B141A), surface = Color(0x8C121E26), raised = Color(0x1478E6BE),
    line = Color(0x1AA0E1D2), line3 = Color(0x3DA0E1D2),
    text = Color(0xFFD6F6EC), soft = Color(0xFFA8E2D1), muted = Color(0xFF7DB3A7),
    green = Color(0xFF52E3A4), greenInk = Color(0xFF03150D), greenDark = Color(0x2452E3A4), greenTint = Color(0x1452E3A4),
    maple = Color(0xFFE2513F), mapleText = Color(0xFFFF8A75), mapleTint = Color(0x40E2513F),
    amber = Color(0xFFF2C063), warnBg = Color(0xFF2A2414), warnLine = Color(0xFF5C4B22), warnText = Color(0xFFF6E0AE),
    teal = Color(0xFF9C8CFF), tree = Color(0xFF0E1A1E),
    avatars = listOf(
        Color(0xFF123A2C) to Color(0xFFA8F5D3), Color(0xFF25224A) to Color(0xFFD2CBFF), Color(0xFF12304A) to Color(0xFFBFE6FF),
        Color(0xFF3A1F30) to Color(0xFFFFC6DE), Color(0xFF3A2E18) to Color(0xFFF6DDA8),
    ),
    action = Color(0xFF52E3A4), onAction = Color(0xFF03150D),
    chipOn = Color(0xFF52E3A4), onChipOn = Color(0xFF04110C),
    solid = Color(0xFF0E171D), heading = Color(0xFF8DF0C3),
)

val Palettes = listOf(Autumn to "Autumn", Winter to "Winter", Northern to "Northern Lights")

/**
 * The colours of the theme in use. Every screen reads these, so switching
 * the theme redraws everything (the palette is Compose state).
 */
object Tl {
    var palette by mutableStateOf(Autumn)
        private set

    fun use(id: String?) {
        palette = Palettes.firstOrNull { it.first.id == id }?.first ?: Autumn
    }

    val ground get() = palette.ground
    val panel get() = palette.panel
    val surface get() = palette.surface
    val raised get() = palette.raised
    val line get() = palette.line
    val line3 get() = palette.line3
    val text get() = palette.text
    val soft get() = palette.soft
    val muted get() = palette.muted
    val green get() = palette.green
    val greenInk get() = palette.greenInk
    val greenDark get() = palette.greenDark
    val greenTint get() = palette.greenTint
    val maple get() = palette.maple
    val mapleText get() = palette.mapleText
    val mapleTint get() = palette.mapleTint
    val amber get() = palette.amber
    val warnBg get() = palette.warnBg
    val warnLine get() = palette.warnLine
    val warnText get() = palette.warnText
    val teal get() = palette.teal
    val tree get() = palette.tree
    val action get() = palette.action
    val onAction get() = palette.onAction
    val chipOn get() = palette.chipOn
    val onChipOn get() = palette.onChipOn
    val solid get() = palette.solid
    val heading get() = palette.heading
}

/** Shipped with the app (SIL Open Font License) so every phone, and the
 *  desktop app, look the same: Noto Serif for headings and posts, Roboto
 *  for the interface and buttons. */
val Serif = FontFamily(
    Font(R.font.noto_serif_regular, FontWeight.Normal),
    Font(R.font.noto_serif_semibold, FontWeight.SemiBold),
    Font(R.font.noto_serif_semibold, FontWeight.Bold),
    Font(R.font.noto_serif_italic, FontWeight.Normal, FontStyle.Italic),
)
val Sans = FontFamily(
    Font(R.font.roboto_regular, FontWeight.Normal),
    Font(R.font.roboto_medium, FontWeight.Medium),
    Font(R.font.roboto_medium, FontWeight.SemiBold),
    Font(R.font.roboto_medium, FontWeight.Bold),
)

private fun TextStyle.sans() = copy(fontFamily = Sans)

@Composable
fun TreelineTheme(content: @Composable () -> Unit) {
    val p = Tl.palette
    // Every Material colour slot is set from the theme. Left unset, Material
    // falls back to its own purple baseline, which showed through in the
    // tab bar's selection pill, dialogs, menus, chips and switches.
    val sheet = p.solid
    val raisedSolid = androidx.compose.ui.graphics.lerp(p.solid, p.text, if (p.light) 0.04f else 0.06f)
    val higher = androidx.compose.ui.graphics.lerp(p.solid, p.text, if (p.light) 0.07f else 0.10f)
    val scheme = (if (p.light) lightColorScheme() else darkColorScheme()).copy(
        primary = p.green, onPrimary = p.greenInk,
        primaryContainer = p.greenTint, onPrimaryContainer = p.text,
        inversePrimary = p.green,
        secondary = p.action, onSecondary = p.onAction,
        secondaryContainer = p.greenTint, onSecondaryContainer = p.text,
        tertiary = p.teal, onTertiary = p.ground,
        tertiaryContainer = p.raised, onTertiaryContainer = p.text,
        background = p.ground, onBackground = p.text,
        surface = sheet, onSurface = p.text,
        surfaceVariant = raisedSolid, onSurfaceVariant = p.muted,
        surfaceTint = Color.Transparent,
        inverseSurface = p.text, inverseOnSurface = p.ground,
        error = p.maple, onError = Color.White,
        errorContainer = p.mapleTint, onErrorContainer = p.mapleText,
        outline = p.line3, outlineVariant = p.line,
        scrim = Color(0x99000000),
        surfaceBright = higher, surfaceDim = p.ground,
        surfaceContainerLowest = p.ground, surfaceContainerLow = sheet,
        surfaceContainer = sheet, surfaceContainerHigh = raisedSolid, surfaceContainerHighest = higher,
    )
    MaterialTheme(
        colorScheme = scheme,
        typography = Typography().let { b ->
            Typography(
                displayLarge = b.displayLarge.sans(), displayMedium = b.displayMedium.sans(), displaySmall = b.displaySmall.sans(),
                headlineLarge = b.headlineLarge.sans(), headlineMedium = b.headlineMedium.sans(),
                headlineSmall = TextStyle(fontFamily = Serif, fontSize = 26.sp, fontWeight = FontWeight.Normal, color = p.heading),
                titleLarge = TextStyle(fontFamily = Serif, fontSize = 22.sp, color = p.heading),
                titleMedium = b.titleMedium.sans(), titleSmall = b.titleSmall.sans(),
                bodyLarge = TextStyle(fontFamily = Serif, fontSize = 17.sp, lineHeight = 25.sp),
                bodyMedium = b.bodyMedium.sans(), bodySmall = b.bodySmall.sans(),
                // Buttons, chips and tabs: Roboto Medium, as Material draws them.
                labelLarge = b.labelLarge.sans(), labelMedium = b.labelMedium.sans(), labelSmall = b.labelSmall.sans(),
            )
        },
        content = content,
    )
}
