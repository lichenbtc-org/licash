package org.licash.wallet.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

private val Ink = Color(0xFF0F1214)
private val Slate = Color(0xFF181D20)
private val Lichen = Color(0xFFA8E06C)
private val Moss = Color(0xFF6FB7A8)
private val Mist = Color(0xFFE7ECE9)
private val Dim = Color(0xFF8A9590)

internal val DarkColors = darkColorScheme(
    primary = Lichen,
    onPrimary = Ink,
    secondary = Moss,
    onSecondary = Ink,
    background = Ink,
    onBackground = Mist,
    surface = Ink,
    onSurface = Mist,
    surfaceVariant = Slate,
    onSurfaceVariant = Dim,
    primaryContainer = Color(0xFF2C3A22),
    onPrimaryContainer = Lichen,
    // A second button, of the same green as the first, quieter.
    secondaryContainer = Color(0xFF2C3A22),
    onSecondaryContainer = Lichen,
    tertiary = Moss,
    surfaceContainerLowest = Ink,
    surfaceContainerLow = Color(0xFF14181B),
    surfaceContainer = Slate,
    surfaceContainerHigh = Color(0xFF20262A),
    surfaceContainerHighest = Color(0xFF283033),
    outline = Color(0xFF39423F),
    outlineVariant = Color(0xFF2A3230),
    error = Color(0xFFFF8A80),
)

internal val LightColors = lightColorScheme(
    primary = Color(0xFF3F7D20),
    onPrimary = Color.White,
    secondary = Color(0xFF2F7F70),
    background = Color(0xFFF6F4EE),
    onBackground = Color(0xFF151916),
    surface = Color(0xFFF6F4EE),
    onSurface = Color(0xFF151916),
    surfaceVariant = Color(0xFFEAE7DF),
    onSurfaceVariant = Color(0xFF5E665F),
    primaryContainer = Color(0xFFD9EDC4),
    onPrimaryContainer = Color(0xFF1E3D0E),
    secondaryContainer = Color(0xFFDDEDCC),
    onSecondaryContainer = Color(0xFF2E5E17),
    tertiary = Color(0xFF2F7F70),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainerLow = Color(0xFFF1EEE7),
    surfaceContainer = Color(0xFFEDEAE2),
    surfaceContainerHigh = Color(0xFFE4E1D8),
    surfaceContainerHighest = Color(0xFFDDDAD0),
    outline = Color(0xFFC9C5BA),
    outlineVariant = Color(0xFFDDD9CE),
)

// What the balance is told apart by, three colors of their own: bitcoin held onchain (amber), what
// contracts protect (the primary green), and a reserve held in them (blue). Each clears 3:1 on both
// backgrounds. The web's --onchain and --reserve (style.css) are the same.
private val OnchainDark = Color(0xFFF2A93B)
private val OnchainLight = Color(0xFFA85F00)
private val ReserveDark = Color(0xFF8FB4FF)
private val ReserveLight = Color(0xFF3C63B5)
private val HubReserveDark = Color(0xFFD0A8FF)
private val HubReserveLight = Color(0xFF7A4BC2)

// What a contract costs her, the hub's fee in its flow picture: a rose, apart from the reserve's blue,
// the spendable green and the hub's violet, 3:1 and more on both backgrounds. The web's --cost.
private val CostDark = Color(0xFFF48FB8)
private val CostLight = Color(0xFFB0306A)

// The swap or payout provider's part of a fee, apart from the hub's (the primary green) and the
// Bitcoin network's (onchain, amber): a violet, 3:1 and more on both backgrounds. The web's --provider.
private val ProviderDark = Color(0xFFD69AE8)
private val ProviderLight = Color(0xFF8A3FA0)

private val ColorScheme.dark: Boolean get() = background.luminance() < 0.5f

/** The color of bitcoin held onchain, in the balance's bar and legend. */
internal val ColorScheme.onchain: Color get() = if (dark) OnchainDark else OnchainLight

/** The color of a reserve held in a contract, in the balance's bar and legend. */
internal val ColorScheme.reserve: Color get() = if (dark) ReserveDark else ReserveLight

/** The color of the hub's reserve in a contract's lock, apart from the pool (green) and hers (blue). The web's --hub-reserve is the same. */
internal val ColorScheme.hubReserve: Color get() = if (dark) HubReserveDark else HubReserveLight

/** The color of what a contract costs, its hub fee in the flow picture. */
internal val ColorScheme.cost: Color get() = if (dark) CostDark else CostLight

/** The color of a swap or payout provider's part of a fee, in a fee's bar and legend. */
internal val ColorScheme.provider: Color get() = if (dark) ProviderDark else ProviderLight

/** Big figures with digits of one width, so that amounts do not jump. */
val Figures = TextStyle(
    fontSize = 56.sp,
    lineHeight = 60.sp,
    fontWeight = FontWeight.SemiBold,
    letterSpacing = (-1).sp,
    fontFeatureSettings = "tnum",
)

/** The amount a screen is about, under its title: smaller than Home's. */
val Heading = TextStyle(
    fontSize = 36.sp,
    lineHeight = 44.sp,
    fontWeight = FontWeight.SemiBold,
    letterSpacing = (-0.5).sp,
    fontFeatureSettings = "tnum",
)

/** An amount or a value in a row: digits of one width, to line up down a list. */
val Amounts = TextStyle(
    fontSize = 16.sp,
    lineHeight = 24.sp,
    letterSpacing = 0.5.sp,
    fontFeatureSettings = "tnum",
)

@Composable
fun LicashTheme(content: @Composable () -> Unit) {
    val base = Typography()
    val typography = base.copy(
        titleLarge = base.titleLarge.copy(fontWeight = FontWeight.SemiBold),
        labelLarge = base.labelLarge.copy(fontWeight = FontWeight.SemiBold, fontSize = 16.sp),
    )
    MaterialTheme(
        colorScheme = if (isSystemInDarkTheme()) DarkColors else LightColors,
        typography = typography,
        content = content,
    )
}
