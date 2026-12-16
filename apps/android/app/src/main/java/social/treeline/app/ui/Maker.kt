package social.treeline.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

private val EnsignRed = Color(0xFFC8102E)
private val UnionBlue = Color(0xFF012169)
private val ShieldGold = Color(0xFFE8B04B)
private val ShieldBlue = Color(0xFF1E4E9C)

/** The Canadian Red Ensign, drawn small (2:1), the same as on the desktop. */
@Composable
fun RedEnsign(modifier: Modifier = Modifier) {
    Canvas(modifier.size(24.dp, 12.dp).semantics { contentDescription = "Canadian Red Ensign" }) {
        val u = size.width / 60f // drawn on a 60 × 30 grid
        drawRect(EnsignRed)
        // The Union Jack in the canton.
        clipRect(0f, 0f, 30 * u, 15 * u) {
            drawRect(UnionBlue, size = Size(30 * u, 15 * u))
            for ((w, c) in listOf(3f to Color.White, 1.2f to EnsignRed)) {
                drawLine(c, Offset(0f, 0f), Offset(30 * u, 15 * u), w * u)
                drawLine(c, Offset(30 * u, 0f), Offset(0f, 15 * u), w * u)
            }
            for ((w, c) in listOf(5f to Color.White, 3f to EnsignRed)) {
                drawLine(c, Offset(15 * u, 0f), Offset(15 * u, 15 * u), w * u)
                drawLine(c, Offset(0f, 7.5f * u), Offset(30 * u, 7.5f * u), w * u)
            }
        }
        // The shield in the fly.
        val x = 39.5f * u
        val y = 8.5f * u
        val shield = Path().apply {
            moveTo(x, y); lineTo(x + 11 * u, y); lineTo(x + 11 * u, y + 7 * u)
            quadraticBezierTo(x + 11 * u, y + 12 * u, x + 5.5f * u, y + 14 * u)
            quadraticBezierTo(x, y + 12 * u, x, y + 7 * u); close()
        }
        drawPath(shield, Color.White)
        drawRect(EnsignRed, Offset(x + .3f * u, y + .3f * u), Size(5.2f * u, 2.6f * u))
        drawRect(ShieldGold, Offset(x + 5.5f * u, y + .3f * u), Size(5.2f * u, 2.6f * u))
        drawRect(ShieldBlue, Offset(x + .3f * u, y + 2.9f * u), Size(10.4f * u, 2.6f * u))
        for (cx in listOf(3.4f, 5.5f, 7.6f)) drawCircle(EnsignRed, 1f * u, Offset(x + cx * u, y + 8.6f * u))
    }
}

/** "Made in Canada by JGG", in fine print. */
@Composable
fun MakerMark() {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(7.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RedEnsign()
        Muted("Made in Canada by JGG", 11)
    }
}
