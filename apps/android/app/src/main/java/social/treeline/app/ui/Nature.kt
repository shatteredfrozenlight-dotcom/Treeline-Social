package social.treeline.app.ui

import androidx.compose.foundation.Canvas
import social.treeline.app.R
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.Brush
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.RepeatMode
import androidx.compose.ui.platform.LocalContext
import android.provider.Settings
import androidx.compose.runtime.remember
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.text.TextStyle
import kotlinx.coroutines.launch
import org.json.JSONObject

// ---------------- Icons ----------------

internal fun filledIcon(name: String, vararg paths: String): ImageVector {
    val b = ImageVector.Builder(name = name, defaultWidth = 24.dp, defaultHeight = 24.dp, viewportWidth = 24f, viewportHeight = 24f)
    for (d in paths) b.addPath(pathData = addPathNodes(d), fill = SolidColor(Color.Black))
    return b.build()
}

/** A maple leaf: the badge for people you've vouched for. */
val MapleLeaf: ImageVector = filledIcon(
    "maple",
    "M12 2l1.6 4.2 3-1.5-.8 4.3 3.6-1.2-1.6 3.6 3.2 1.1-4.6 3.4.9 2.3-4.3-.8V22h-2v-5.6l-4.3.8.9-2.3L2.8 11.5 6 10.4 4.4 6.8 8 8l-.8-4.3 3 1.5Z",
)

/** Two footprints: how a post walked here. */
val Footprints: ImageVector = filledIcon(
    "footprints",
    "M7 20c-1.5 0-2.5-1.2-2.3-3l.6-4c.2-1.4 1.5-2 2.6-1.4 1 .5 1.4 1.7 1.2 3l-.6 3.6C8.3 19.3 7.8 20 7 20Z",
    "M16 14c-1.4 0-2.3-1.1-2.1-2.8l.5-3.7c.2-1.3 1.4-1.9 2.4-1.3.9.5 1.3 1.6 1.1 2.8l-.5 3.4c-.2 1-.7 1.6-1.4 1.6Z",
)

@Composable
fun MapleBadge() {
    Icon(MapleLeaf, contentDescription = "Vouched for", tint = Tl.mapleText, modifier = Modifier.size(15.dp))
}

// ---------------- The treeline ----------------

/**
 * The top of every tab: the logo and the name, in the theme's colours
 * (glowing a little in Autumn and Northern Lights), with the row of trees
 * from the desktop sidebar.
 */
/** "Treeline" in the theme's colours: gradient and glow in Autumn and
 *  Northern Lights, spruce green in Winter. */
@Composable
fun Wordmark(size: androidx.compose.ui.unit.TextUnit) {
    val id = Tl.palette.id
    val brush = when (id) {
        "autumn" -> Brush.horizontalGradient(0f to Color(0xFFF6C46E), 0.7f to Color(0xFFEE8A44), 1f to Color(0xFFE0553A))
        "northern" -> Brush.horizontalGradient(0f to Color(0xFF8DF0C3), 0.55f to Color(0xFF7FD9F0), 1f to Color(0xFFB7A8FF))
        else -> null
    }
    val glow = when (id) {
        "autumn" -> Color(0x40E2782F)
        "northern" -> Color(0x5952E3A4)
        else -> Color.Transparent
    }
    val base = TextStyle(
        fontFamily = Serif,
        fontWeight = FontWeight.SemiBold,
        fontSize = size,
        shadow = Shadow(glow, Offset.Zero, blurRadius = 36f),
    )
    Text("Treeline", style = if (brush != null) base.copy(brush = brush) else base.copy(color = Tl.heading))
}

@Composable
fun BrandHeader(modifier: Modifier = Modifier, onMenu: (() -> Unit)? = null) {
    // One slim bar (a phone has little height to spare): the menu button,
    // the logo and name on the left, the row of trees along the right, a
    // hairline under it.
    Box(modifier.fillMaxWidth().statusBarsPadding().height(60.dp)) {
        TreelineStrip(Modifier.align(Alignment.BottomEnd).fillMaxWidth(0.62f).height(52.dp))
        Row(Modifier.align(Alignment.CenterStart).padding(start = if (onMenu != null) 4.dp else 16.dp), verticalAlignment = Alignment.CenterVertically) {
            if (onMenu != null) MenuButton(onMenu)
            Image(painterResource(R.drawable.treeline_logo), contentDescription = null, modifier = Modifier.size(30.dp))
            Spacer(Modifier.width(10.dp))
            Wordmark(23.sp)
        }
        Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(1.dp).background(Tl.line))
    }
}

/** A row of evergreens with one red maple among them, under the header. */
@Composable
fun TreelineStrip(modifier: Modifier = Modifier) {
    val id = Tl.palette.id
    // back, middle, front, and the glow behind them
    val (back, mid, front, glow) = when (id) {
        "winter" -> listOf(Color(0xFFB9C8D1), Color(0xFF6F917E), Color(0xFF2B5039), Color(0x3896AFC8))
        "northern" -> listOf(Color(0xFF16323A), Color(0xFF0C1C22), Color(0xFF03070A), Color(0x4D52E3A4))
        else -> listOf(Color(0xFF2E2622), Color(0xFF161813), Color(0xFF050605), Color(0x6BE8702C))
    }
    val maples = listOf(Color(0xFF94301F), Color(0xFFA8531F), Color(0xFFA67F2B))
    val paths = remember {
        listOf(
            TREELINE_BACK, TREELINE_MID, TREELINE_FRONT,
            TREELINE_MAPLE_A, TREELINE_MAPLE_B, TREELINE_MAPLE_C, TREELINE_SNOWBANK,
        ).map { PathParser().parsePathString(it).toPath() }
    }
    Canvas(modifier.fillMaxWidth().height(60.dp)) {
        drawRect(
            Brush.radialGradient(
                listOf(glow, Color.Transparent),
                center = Offset(size.width / 2, size.height),
                radius = size.width * 0.55f,
            ),
        )
        // fill the width, keep the trees standing on the bottom edge
        val k = maxOf(size.width / TREELINE_W, size.height / TREELINE_H)
        val dx = (size.width - TREELINE_W * k) / 2
        val dy = size.height - TREELINE_H * k
        val snow = id == "winter"
        translate(dx, dy) {
            scale(k, k, pivot = Offset.Zero) {
                drawPath(paths[0], back)
                // snow on the branch tops: a white copy a touch higher, behind
                if (snow) translate(0f, -0.9f) { drawPath(paths[1], Color.White) }
                drawPath(paths[1], mid)
                if (id == "autumn") {
                    for (i in 0..2) drawPath(paths[3 + i], maples[i])
                }
                if (snow) translate(0f, -1.1f) { drawPath(paths[2], Color.White) }
                drawPath(paths[2], front)
                if (snow) drawPath(paths[6], Color.White)
            }
        }
    }
}

/**
 * The sky behind every screen: a sunset glow for Autumn, the aurora and
 * stars for Northern Lights, plain snow-white for Winter. The aurora drifts
 * slowly, unless animations are turned off on the phone.
 */
@Composable
fun ThemeBackdrop(modifier: Modifier = Modifier) {
    val id = Tl.palette.id
    val ctx = LocalContext.current
    val still = remember {
        Settings.Global.getFloat(ctx.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    }
    val stars = remember {
        val r = java.util.Random(7)
        List(70) { Triple(r.nextFloat(), r.nextFloat() * 0.5f, 0.6f + r.nextFloat() * 0.9f) }
    }
    val drift = if (id == "northern" && !still) {
        val t = rememberInfiniteTransition(label = "aurora")
        t.animateFloat(-0.04f, 0.04f, infiniteRepeatable(tween(40_000), RepeatMode.Reverse), label = "drift").value
    } else 0f
    Canvas(modifier.fillMaxSize()) {
        val w = size.width
        val h = size.height
        fun glow(c: Color, x: Float, y: Float, r: Float, stretch: Float = 1f) {
            scale(1f, stretch, pivot = Offset(x * w, y * h)) {
                drawCircle(Brush.radialGradient(listOf(c, Color.Transparent), center = Offset(x * w, y * h), radius = r * w), r * w, Offset(x * w, y * h))
            }
        }
        when (id) {
            "northern" -> {
                drawRect(Brush.verticalGradient(listOf(Color(0xFF05080D), Color(0xFF071016), Color(0xFF0A171A))))
                for ((x, y, r) in stars) drawCircle(Color.White.copy(alpha = 0.55f), r, Offset(x * w, y * h))
                val d = drift
                glow(Color(0x6652E3A4), 0.10f + d, 0.10f, 0.45f, 1.6f)
                glow(Color(0x5546E1AF), 0.40f + d, 0.06f, 0.40f, 1.8f)
                glow(Color(0x4D7896FF), 0.65f - d, 0.08f, 0.40f, 1.5f)
                glow(Color(0x4D9C78FF), 0.95f - d, 0.04f, 0.38f, 1.6f)
            }
            "autumn" -> {
                drawRect(Brush.verticalGradient(listOf(Color(0xFF120F0C), Color(0xFF0D100D), Color(0xFF0B0D0B))))
                glow(Color(0x33E2782F), 0.12f, 0f, 0.6f, 0.6f)
                glow(Color(0x29CC3B2B), 0.6f, -0.02f, 0.55f, 0.6f)
                glow(Color(0x1AE3B04E), 0.95f, 0f, 0.45f, 0.6f)
            }
            else -> drawRect(Tl.ground)
        }
    }
}

// ---------------- On / off ----------------

/** A filled dot when on, a hollow ring when off: never colour alone. */
@Composable
fun StatusDot(on: Boolean) {
    if (on) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(Tl.green))
    } else {
        Box(Modifier.size(8.dp).border(1.5.dp, Tl.muted, CircleShape))
    }
}

// ---------------- Radio icons ----------------

private fun strokeIcon(name: String, d: String): ImageVector =
    ImageVector.Builder(name = name, defaultWidth = 24.dp, defaultHeight = 24.dp, viewportWidth = 24f, viewportHeight = 24f)
        .addPath(
            pathData = addPathNodes(d), stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f,
            strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round,
        )
        .build()

private val RadioIcons = mapOf(
    "WLAN" to strokeIcon("wlan", "M2 9a15 15 0 0 1 20 0M5 12.5a10 10 0 0 1 14 0M8.5 16a5 5 0 0 1 7 0M12 19.5h.01"),
    "Wi-Fi Direct" to strokeIcon("wifi-direct", "M7 7h10M14 4l3 3-3 3M17 17H7M10 14l-3 3 3 3"),
    "Bluetooth" to strokeIcon("bluetooth", "M7 7l10 10-5 4V3l5 4L7 17"),
)

/** A radio's icon; the one in use is brighter. */
@Composable
fun RadioIcon(kind: String, inUse: Boolean) {
    val icon = RadioIcons[kind] ?: return
    Icon(
        icon,
        contentDescription = kind + if (inUse) " (in use)" else "",
        tint = if (inUse) Tl.teal else Tl.muted.copy(alpha = 0.6f),
        modifier = Modifier.padding(start = 6.dp).size(18.dp),
    )
}

// ---------------- The trail ----------------

/** "Walked here": how a post reached this phone. */
@Composable
fun Trail(p: JSONObject) {
    if (p.optBoolean("mine")) return
    val hops = p.optInt("hops")
    val via = p.optString("via").takeIf { it.isNotEmpty() && it != "null" }
    val (lead, rest) = if (hops == 0) {
        "Straight from them" to (via?.let { " over $it" } ?: "")
    } else {
        "Walked here" to " · passed through $hops ${if (hops == 1) "person" else "people"}" + (via?.let { " · last hop over $it" } ?: "")
    }
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Tl.raised).padding(horizontal = 10.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Footprints, contentDescription = null, tint = Tl.teal, modifier = Modifier.size(17.dp))
        Spacer(Modifier.width(8.dp))
        Text(lead, color = Tl.text, fontWeight = FontWeight.SemiBold, fontSize = 12.sp)
        Text(rest, color = Tl.muted, fontSize = 12.sp)
    }
}

// ---------------- Theme picker ----------------

@Composable
fun ThemePicker() {
    val scope = rememberCoroutineScope()
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        for ((p, label) in Palettes) {
            val on = Tl.palette.id == p.id
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp))
                    .background(if (on) Tl.raised else Color.Transparent)
                    .selectable(selected = on, role = Role.RadioButton) {
                        Tl.use(p.id)
                        scope.launch { app.call { it.setTheme(p.id) } }
                    }
                    .padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // A swatch: the theme's ground and its accent.
                Canvas(Modifier.size(20.dp).clip(CircleShape).border(1.dp, Tl.line3, CircleShape)) {
                    drawRect(p.ground)
                    val t = Path().apply {
                        moveTo(size.width, 0f)
                        lineTo(size.width, size.height)
                        lineTo(0f, size.height)
                        close()
                    }
                    drawPath(t, if (p.id == "autumn") p.maple else p.green)
                }
                Spacer(Modifier.width(12.dp))
                Text(label, color = Tl.text, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal)
                Spacer(Modifier.weight(1f))
                if (on) Text("In use", color = Tl.muted, fontSize = 12.sp)
            }
        }
    }
}

// ---------------- The campfire (live Space) ----------------
//
// The forest picture (res/drawable-nodpi/campfire_forest.jpg, 1536×1024) is
// the scene. Speakers sit round the fire as illustrated people (Figures.kt),
// each the one they picked, lit by the flames and facing them. The same
// places as the desktop app (app.js SLOTS): each has a seat (log top,
// stump, flat boulder) for people drawn with their legs down, and ground
// in front of it for people drawn sitting, kneeling or squatting.

private const val IW = 1536f
private const val IH = 1024f

/** Each place: the seat (x, y) and the ground in front of it (x, y), in image pixels. */
private val Spots = listOf(
    (450f to 622f) to (480f to 718f),   // left log, fire end
    (1090f to 634f) to (1060f to 722f), // right log, fire end
    (1350f to 650f) to (1355f to 792f), // the stump / in front of it
    (300f to 625f) to (310f to 714f),   // left log, far end
    (1210f to 632f) to (1200f to 724f), // right log, by the stump
    (200f to 730f) to (200f to 735f),   // the flat boulder bottom-left
)

/** People further back look smaller: image pixels per drawing unit. */
private fun figureScale(y: Float) = 0.088f + (y - 620f) * 0.0001f

private const val FIRE_X = 770f

@Composable
fun Campfire(
    v: JSONObject,
    speakers: List<JSONObject>,
    floorId: String?,
    waiting: Set<String>,
    isHost: Boolean,
    onAudience: (String) -> Unit,
) {
    val seated = speakers.take(Spots.size)
    val extra = speakers.size - seated.size
    val listeners = if (v.isNull("listeners")) null else v.optInt("listeners")
    val n = listeners?.let { if (isHost) it else maxOf(1, it) }
    // On a phone there's no pointing: the host taps someone to see "To audience".
    var picked by remember { mutableStateOf<String?>(null) }
    BoxWithConstraints(
        Modifier.fillMaxWidth().aspectRatio(IW / IH).clip(RoundedCornerShape(20.dp))
            .border(1.dp, Color(0x47B8D2C2), RoundedCornerShape(20.dp))
            .semantics { contentDescription = "Speakers sitting around the fire" },
    ) {
        val w = maxWidth
        val h = maxHeight
        Image(
            painterResource(R.drawable.campfire_forest),
            contentDescription = null,
            contentScale = ContentScale.FillBounds,
            modifier = Modifier.fillMaxSize(),
        )
        val ctx = LocalContext.current
        val placed = seated.mapIndexed { i, s ->
            val (seat, ground) = Spots[i]
            val facesLeft = seat.first > FIRE_X
            Triple(seat.first, placeFigure(ctx, s.optInt("figure", 1), seat, ground, facesLeft, ::figureScale), s)
        }
        val xs = placed.map { it.first }
        // Further back first, so people nearer the front are drawn over them.
        for ((x, at, s) in placed.sortedBy { it.second.y }) {
            val sameSide = xs.filter { (it > FIRE_X) == (x > FIRE_X) }.sorted()
            val up = sameSide.indexOf(x) % 2 == 1
            PersonByFire(s, x > FIRE_X, at, w, h, floorId, waiting, isHost, up, picked == s.getString("id"), { picked = if (picked == it) null else it }, onAudience)
        }
        Text(
            (if (n == null) "Listening around the fire" else "$n listening around the fire") +
                (if (extra > 0) " · $extra more on stage" else "") + (if (floorId == null) " · the floor is open" else ""),
            color = Color(0xFFFFF4DF), fontSize = 11.sp,
            modifier = Modifier.padding(8.dp).clip(RoundedCornerShape(12.dp)).background(Color(0xB8040C0B))
                .padding(horizontal = 10.dp, vertical = 4.dp),
        )
    }
}

@Composable
private fun PersonByFire(
    s: JSONObject,
    facesLeft: Boolean,
    at: Placed,
    w: androidx.compose.ui.unit.Dp,
    h: androidx.compose.ui.unit.Dp,
    floorId: String?,
    waiting: Set<String>,
    isHost: Boolean,
    up: Boolean,
    picked: Boolean,
    pick: (String) -> Unit,
    onAudience: (String) -> Unit,
) {
    val id = s.getString("id")
    val holding = id == floorId
    val figure = s.optInt("figure", 1)
    val ph = h * (at.height / IH)
    val pw = w * (at.width / IW)
    val left = w * (at.left / IW)
    val top = h * (at.top / IH)
    val cx = left + pw / 2
    val canMove = isHost && !s.optBoolean("host")
    FigureCanvas(
        figure, facesLeft = facesLeft, speaking = holding,
        modifier = Modifier.offset(x = left, y = top).width(pw).height(ph)
            .then(if (canMove) Modifier.selectable(selected = picked, role = Role.Button) { pick(id) } else Modifier),
    )
    // The name tag above them: their badge, first name, and what they're doing.
    val lift = if (up) 26.dp else 0.dp
    val name = s.optString("name").substringBefore(" ~").substringBefore(" ").ifBlank { s.optString("name") }
    Box(
        Modifier.offset(x = cx - 60.dp, y = top - 66.dp - lift).width(120.dp).height(64.dp),
        contentAlignment = Alignment.BottomCenter,
    ) {
        Column(
            Modifier.clip(RoundedCornerShape(12.dp)).background(Color(0xCC050D0C))
                .border(1.dp, if (holding) Color(0xFFFFB25E) else Color(0x47E2D2B1), RoundedCornerShape(12.dp))
                .padding(start = 3.dp, end = 8.dp, top = 2.dp, bottom = 2.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Avatar(s.optString("name"), id, 16)
                Spacer(Modifier.width(4.dp))
                Text(if (s.optBoolean("me")) "You" else name, color = Color(0xFFFFF8E9), fontWeight = FontWeight.Bold, fontSize = 11.sp, maxLines = 1)
            }
            Text(
                when {
                    holding -> "Speaking"
                    else -> (if (id in waiting) "✋ " else "") + if (s.optBoolean("host")) "Host" else if (s.optBoolean("cohost")) "Co-host" else "Speaker"
                },
                color = if (holding) Color(0xFFFFD18A) else if (s.optBoolean("host")) Color(0xFFB9E8C7) else Color(0xFFD8D9CB),
                fontSize = 9.sp, fontWeight = if (holding) FontWeight.Bold else FontWeight.Normal, maxLines = 1,
            )
            if (canMove && picked) {
                Text(
                    "To audience", color = Color(0xFFD8D9CB), fontSize = 9.sp,
                    modifier = Modifier.clip(RoundedCornerShape(6.dp)).selectable(selected = false, role = Role.Button) { onAudience(id) }
                        .padding(horizontal = 6.dp, vertical = 1.dp),
                )
            }
        }
    }
}
