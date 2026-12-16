package social.treeline.app.ui

import android.content.Context
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.platform.LocalContext
import org.json.JSONArray

/**
 * The people around the fire in Voices: Open Peeps by Pablo Stanley (CC0,
 * free for any use), from assets/figures.json (built by
 * tools/figures/build.py, the same drawings as the desktop app).
 *
 * Each is drawn in ink (dark lines and fills) and paper (skin and light
 * clothes); the paper is lit by the fire, warm on the side facing it.
 */
class FigureArt(
    val x: Float, val y: Float, val w: Float, val h: Float,
    /** Where they meet what they sit on (drawing units), and whether that's a seat (legs hanging) or the ground. */
    val seatX: Float, val seatY: Float, val onSeat: Boolean,
    val shapes: List<Pair<Path, Boolean>>,
)

private var figureCache: List<FigureArt>? = null

fun figures(ctx: Context): List<FigureArt> {
    figureCache?.let { return it }
    val text = ctx.assets.open("figures.json").bufferedReader().use { it.readText() }
    val all = JSONArray(text)
    val out = (0 until all.length()).map { i ->
        val f = all.getJSONObject(i)
        val b = f.getJSONArray("box")
        val p = f.getJSONArray("p")
        val shapes = (0 until p.length()).map { j ->
            val s = p.getJSONArray(j)
            val kind = s.getString(2)
            val path = PathParser().parsePathString(s.getString(3)).toPath()
            path.translate(Offset(s.getDouble(0).toFloat(), s.getDouble(1).toFloat()))
            if (kind.endsWith("e")) path.fillType = PathFillType.EvenOdd
            path to kind.startsWith("p")
        }
        val bx = b.getDouble(0).toFloat(); val by = b.getDouble(1).toFloat()
        val bw = b.getDouble(2).toFloat(); val bh = b.getDouble(3).toFloat()
        val seat = f.optJSONArray("seat")
        FigureArt(
            bx, by, bw, bh,
            seat?.getDouble(0)?.toFloat() ?: (bx + bw / 2), seat?.getDouble(1)?.toFloat() ?: (by + bh),
            seat?.getString(2) == "b",
            shapes,
        )
    }
    figureCache = out
    return out
}

private val Ink = Color(0xFF160F0B)

/**
 * Figure `n` (1-12) filling the box it's given (bottom-aligned).
 * `facesLeft` mirrors it so it faces the fire from the far side.
 */
@Composable
fun FigureCanvas(n: Int, facesLeft: Boolean, speaking: Boolean, modifier: Modifier = Modifier) {
    val all = figures(LocalContext.current)
    val art = all[(n.coerceIn(1, all.size)) - 1]
    val near = if (speaking) Color(0xFFFFE4BD) else Color(0xFFF8D4A3)
    val mid = Color(0xFFE2B083)
    val far = Color(0xFFA87B5E)
    Canvas(modifier) {
        val k = minOf(size.width / art.w, size.height / art.h)
        val ox = (size.width - art.w * k) / 2f
        val oy = size.height - art.h * k
        if (speaking) {
            // The ember glow of whoever has the floor.
            drawCircle(
                Brush.radialGradient(listOf(Color(0x99FF9A40), Color(0x00FF9A40)), center = Offset(size.width / 2, size.height * 0.55f), radius = size.width * 0.75f),
                radius = size.width * 0.75f, center = Offset(size.width / 2, size.height * 0.55f),
            )
        }
        // Mirrored: start from the right edge and draw with x flipped.
        translate(ox + if (facesLeft) art.w * k else 0f, oy) {
            scale(if (facesLeft) -k else k, k, pivot = Offset.Zero) {
                translate(-art.x, -art.y) {
                    // The drawings face right; mirrored, the light mirrors with
                    // them, so in their own space it always comes from the right.
                    val lit = Brush.horizontalGradient(0f to far, 0.35f to mid, 1f to near, startX = art.x, endX = art.x + art.w)
                    for ((path, paper) in art.shapes) {
                        if (paper) drawPath(path, lit) else drawPath(path, Ink)
                    }
                }
            }
        }
    }
}

/** Width over height of figure `n`, for laying it out. */
fun figureAspect(ctx: Context, n: Int): Float {
    val all = figures(ctx)
    val a = all[(n.coerceIn(1, all.size)) - 1]
    return a.w / a.h
}

/** Where a figure's drawing goes in a picture: left, top, width, height (picture pixels). */
class Placed(val left: Float, val top: Float, val width: Float, val height: Float, val y: Float)

/**
 * Put figure `n` at a place by the fire: on the seat if it's drawn sitting
 * with its legs down, otherwise on the ground in front. `scale` is picture
 * pixels per drawing unit at that depth.
 */
fun placeFigure(ctx: Context, n: Int, seat: Pair<Float, Float>, ground: Pair<Float, Float>, facesLeft: Boolean, scale: (Float) -> Float): Placed {
    val all = figures(ctx)
    val a = all[(n.coerceIn(1, all.size)) - 1]
    val (x, y) = if (a.onSeat) seat else ground
    val k = scale(y)
    val sx = if (facesLeft) 2 * a.x + a.w - a.seatX else a.seatX // mirrored drawings mirror their seat too
    return Placed(x - (sx - a.x) * k, y - (a.seatY - a.y) * k, a.w * k, a.h * k, y)
}

/** "You around the fire": pick which person sits for you in Voices. */
@Composable
fun FigurePicker(current: Int, pick: (Int) -> Unit) {
    val count = figures(LocalContext.current).size
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Color(0xFF16120E)).padding(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        for (row in (1..count).chunked(4)) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                for (n in row) {
                    val on = n == current
                    Box(
                        Modifier.weight(1f).aspectRatio(0.75f).clip(RoundedCornerShape(10.dp))
                            .then(if (on) Modifier.background(Color(0x14FFA046)).border(2.dp, Color(0xFFFFB25E), RoundedCornerShape(10.dp)) else Modifier)
                            .selectable(selected = on, role = Role.RadioButton) { pick(n) }
                            .semantics { contentDescription = "Person $n" }
                            .padding(5.dp),
                    ) { FigureCanvas(n, facesLeft = false, speaking = on, modifier = Modifier.fillMaxSize()) }
                }
            }
        }
    }
}
