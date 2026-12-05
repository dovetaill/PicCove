package app.piccove.android.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val CoveLightColors = lightColorScheme(
    primary = Color(0xFF245E61),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFD5ECEC),
    onPrimaryContainer = Color(0xFF0A2E30),
    secondary = Color(0xFF4A6365),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFCCE8EA),
    onSecondaryContainer = Color(0xFF051F21),
    tertiary = Color(0xFF525E7D),
    background = Color(0xFFF7FAF9),
    onBackground = Color(0xFF171D1D),
    surface = Color(0xFFFDFEFE),
    onSurface = Color(0xFF171D1D),
    surfaceVariant = Color(0xFFDAE4E5),
    onSurfaceVariant = Color(0xFF3F4849),
    error = Color(0xFFBA1A1A),
)

private val CoveDarkColors = darkColorScheme(
    primary = Color(0xFF6CD2D6),
    onPrimary = Color(0xFF003739),
    primaryContainer = Color(0xFF004F52),
    onPrimaryContainer = Color(0xFF8CF0F4),
    secondary = Color(0xFFB1CBCD),
    onSecondary = Color(0xFF1B3436),
    secondaryContainer = Color(0xFF324B4D),
    onSecondaryContainer = Color(0xFFCCE8EA),
    tertiary = Color(0xFFBAC6EA),
    background = Color(0xFF0E1516),
    onBackground = Color(0xFFDEE4E4),
    surface = Color(0xFF131B1C),
    onSurface = Color(0xFFDEE4E4),
    surfaceVariant = Color(0xFF3F4849),
    onSurfaceVariant = Color(0xFFBEC8C9),
    error = Color(0xFFFFB4AB),
)

@Composable
fun PicCoveTheme(
    themeMode: String = "system",
    content: @Composable () -> Unit,
) {
    val dark = when (themeMode) {
        "dark" -> true
        "light" -> false
        else -> isSystemInDarkTheme()
    }
    MaterialTheme(
        colorScheme = if (dark) CoveDarkColors else CoveLightColors,
        content = content,
    )
}
