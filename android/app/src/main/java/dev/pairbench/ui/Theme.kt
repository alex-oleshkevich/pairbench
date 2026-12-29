package dev.pairbench.ui

import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import dev.pairbench.R

@Immutable
data class Colors(
    val bg: Color, val sf: Color, val ink: Color, val mu: Color, val ln: Color, val hv: Color,
    val ac: Color, val on: Color, val acs: Color, val wa: Color, val was: Color, val er: Color,
    val add: Color, val addi: Color, val del: Color, val deli: Color, val term: Color, val termi: Color,
)

private fun c(v: Long) = Color(0xff000000 or v)

val Light = Colors(
    c(0xf3f5f5), c(0xffffff), c(0x15191b), c(0x566166), c(0xdde2e3), c(0xe9edee),
    c(0x0a665f), c(0xffffff), c(0xe1f0ee), c(0x9a4a06), c(0xfdf1e2), c(0xb3261e),
    c(0xe3f3e6), c(0x1c6b34), c(0xfdeaea), c(0xa3231c), c(0x121617), c(0xdfe6e7),
)
val Dark = Colors(
    c(0x101415), c(0x181d1f), c(0xe8eced), c(0x9ba8ac), c(0x2b3336), c(0x222a2c),
    c(0x6cc7ba), c(0x0b1514), c(0x17332f), c(0xf0b070), c(0x33261a), c(0xff9d94),
    c(0x16301f), c(0x8fdaa4), c(0x3a1f1f), c(0xffaaa3), c(0x0b0e0f), c(0xdfe6e7),
)

private val LocalColors = staticCompositionLocalOf { Light }
val colors: Colors
    @Composable @ReadOnlyComposable get() = LocalColors.current

@OptIn(ExperimentalTextApi::class)
private fun plex(weight: FontWeight) =
    Font(R.font.plex, weight, variationSettings = FontVariation.Settings(FontVariation.weight(weight.weight)))

val Sans = FontFamily(plex(FontWeight.Normal), plex(FontWeight.Medium), plex(FontWeight.SemiBold), plex(FontWeight.Bold))
val Mono = FontFamily(Font(R.font.plexmono))

private fun style(size: Int, weight: FontWeight = FontWeight.Normal) =
    TextStyle(fontFamily = Sans, fontSize = size.sp, lineHeight = 1.45.em, fontWeight = weight)

private val Type = Typography(
    titleLarge = style(20, FontWeight.SemiBold),
    titleMedium = style(17, FontWeight.SemiBold),
    titleSmall = style(15, FontWeight.SemiBold),
    bodyLarge = style(15),
    bodyMedium = style(14),
    bodySmall = style(12),
    labelLarge = style(14, FontWeight.Medium),
    labelMedium = style(13, FontWeight.Medium),
    labelSmall = style(11, FontWeight.Medium),
)

@Composable
fun Theme(dark: Boolean, content: @Composable () -> Unit) {
    val own = if (dark) Dark else Light
    val base = if (dark) darkColorScheme() else lightColorScheme()
    val scheme = base.copy(
        primary = own.ac, onPrimary = own.on, primaryContainer = own.acs, onPrimaryContainer = own.ac,
        secondary = own.ac, onSecondary = own.on, secondaryContainer = own.acs, onSecondaryContainer = own.ink,
        background = own.sf, onBackground = own.ink, surface = own.sf, onSurface = own.ink,
        surfaceVariant = own.hv, onSurfaceVariant = own.mu, outline = own.ln, outlineVariant = own.ln,
        error = own.er, surfaceContainer = own.sf, surfaceContainerHigh = own.sf,
        surfaceContainerHighest = own.hv, surfaceContainerLow = own.sf, surfaceContainerLowest = own.sf,
        surfaceTint = own.sf,
    )
    MaterialTheme(colorScheme = scheme, typography = Type) {
        CompositionLocalProvider(LocalColors provides own, LocalContentColor provides own.ink, content = content)
    }
}
