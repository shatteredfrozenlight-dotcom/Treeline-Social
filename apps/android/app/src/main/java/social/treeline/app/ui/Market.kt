package social.treeline.app.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

// The marketplace: things for sale nearby. A listing is a photo or few, a
// name, a price and a few words, travelling phone to phone like a post. No
// money moves through Treeline; a seller can add a crypto wallet address,
// shown as text and as a QR drawn on this phone.

/** Days until `t` (seconds), at least 0. */
internal fun daysLeft(t: Long): Long = maxOf(0L, (t - System.currentTimeMillis() / 1000 + 86_399) / 86_400)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun MarketScreen(openDm: (Thread) -> Unit) {
    val changes by app.changes.collectAsState()
    var tab by remember { mutableStateOf("all") }
    var onlyMet by remember { mutableStateOf(false) }
    var listings by remember { mutableStateOf(listOf<JSONObject>()) }
    var selling by remember { mutableStateOf(false) }
    var shown by remember { mutableStateOf<JSONObject?>(null) }
    var deals by remember { mutableStateOf(listOf<JSONObject>()) }
    var terms by remember { mutableStateOf(false) }
    var sellApp by remember { mutableStateOf<JSONObject?>(null) }
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    // Picking an app to sell: Shield checks it before anything else.
    val pickApk = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val limit = 60 * 1024 * 1024
            val bytes = withContext(Dispatchers.IO) {
                try { ctx.contentResolver.openInputStream(uri)?.use { readAtMost(it, limit) } } catch (e: Exception) { null }
            }
            when {
                bytes == null -> app.toasts.tryEmit("Couldn't read that app.")
                bytes.size > limit -> app.toasts.tryEmit("This app is over 60 MB, the most Treeline carries.")
                else -> {
                    app.toasts.tryEmit("Shield is checking the app…")
                    app.call { JSONObject(it.inspectApk(bytes)) }?.let {
                        sellApp = it
                        selling = true
                        app.toasts.tryEmit("Shield checked the app. Give a reason for every permission it asks for.")
                    }
                }
            }
        }
    }

    LaunchedEffect(changes, tab, onlyMet) {
        app.call { it.deals() }?.let { deals = JSONArray(it).objects() }
        if (tab == "deals") return@LaunchedEffect
        val r = if (tab == "mine") app.call { it.myListings() } else app.call { it.market(!onlyMet) }
        // Job posts live on the Jobs side.
        r?.let { listings = JSONArray(it).objects().filter { l -> !l.has("job") || l.isNull("job") } }
        // Keep an open listing up to date (sold, renewed…).
        shown?.let { o -> listings.firstOrNull { it.getString("id") == o.getString("id") }?.let { shown = it } }
    }

    LazyVerticalGrid(
        // Two columns on any phone (a 360 dp screen has 328 dp to share).
        columns = GridCells.Adaptive(minSize = 150.dp),
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item(span = { GridItemSpan(maxLineSpan) }) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OfflineBanner()
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Market", style = androidx.compose.material3.MaterialTheme.typography.headlineSmall, modifier = Modifier.weight(1f))
                    var sellMenu by remember { mutableStateOf(false) }
                    Box {
                        TlButton(
                            onClick = { sellMenu = true },
                        ) { Text("Sell") }
                        androidx.compose.material3.DropdownMenu(sellMenu, { sellMenu = false }) {
                            androidx.compose.material3.DropdownMenuItem(
                                text = { Text("Something: a photo, a price, a few words") },
                                onClick = { sellMenu = false; sellApp = null; selling = true },
                            )
                            androidx.compose.material3.DropdownMenuItem(
                                text = { Text("An app (APK), checked by Shield") },
                                onClick = { sellMenu = false; pickApk.launch(arrayOf("application/vnd.android.package-archive", "application/octet-stream")) },
                            )
                        }
                    }
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val waiting = deals.count { !it.optBoolean("buying") && it.optString("status") == "pending" }
                    for ((k, label) in listOf("all" to "For sale", "mine" to "Mine", "deals" to if (waiting > 0) "Deals ($waiting)" else "Deals")) {
                        TlChip(label, tab == k) { tab = k }
                    }
                    if (tab == "all") TlChip("Met only", onlyMet) { onlyMet = !onlyMet }
                }
                if (tab != "mine") MarketNotice { terms = true }
            }
        }
        if (tab == "deals") {
            if (deals.isEmpty()) {
                item(span = { GridItemSpan(maxLineSpan) }) {
                    Column(Modifier.fillMaxWidth().padding(vertical = 48.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text("No deals yet", fontFamily = Serif, fontSize = 20.sp, color = Tl.heading)
                        Spacer(Modifier.height(6.dp))
                        Muted("When you agree to buy something, or someone agrees to buy from you, it shows here. Once a deal is agreed you can each rate how it went.")
                    }
                }
            }
            items(deals, key = { "deal-" + it.getString("id") }, span = { GridItemSpan(maxLineSpan) }) { d ->
                DealCard(d, openTerms = { terms = true }) { openDm(Thread("dm", d.getString("other"), d.optString("other_name"))) }
            }
        } else if (listings.isEmpty()) {
            item(span = { GridItemSpan(maxLineSpan) }) {
                Column(Modifier.fillMaxWidth().padding(vertical = 48.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(
                        if (tab == "mine") "Nothing up for sale yet" else "Nothing for sale nearby yet",
                        fontFamily = Serif, fontSize = 20.sp, color = Tl.heading,
                    )
                    Spacer(Modifier.height(6.dp))
                    Muted(
                        if (tab == "mine") "Put something up: a photo, a price and a few words. It travels to people nearby like a post."
                        else "Listings show up as people's phones and computers come into range.",
                    )
                }
            }
        }
        if (tab != "deals") {
            items(listings, key = { it.getString("id") }) { l -> ListingCard(l, showOwner = tab == "mine") { shown = l } }
        }
    }
    if (terms) TermsDialog { terms = false }

    if (selling) SellDialog(sellApp) { done ->
        selling = false
        sellApp = null
        if (done) tab = "mine"
    }
    shown?.let { l ->
        ListingDialog(l, close = { shown = null }, openTerms = { terms = true }) { t ->
            shown = null
            openDm(t)
        }
    }
}

/** A listing photo, cropped to fill its box (Shield-checked on this phone). */
@Composable
internal fun ListingPhoto(hash: String, ready: Boolean, dim: Boolean, modifier: Modifier) {
    var bmp by remember(hash) { mutableStateOf(bitmaps[hash]) }
    LaunchedEffect(hash, ready) {
        if (bmp == null && ready) {
            val bytes = app.call { it.mediaBytes(hash) }
            if (bytes != null) {
                withContext(Dispatchers.Default) { BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap() }?.let {
                    if (bitmaps.size > 60) bitmaps.clear()
                    bitmaps[hash] = it
                    bmp = it
                }
            }
        }
    }
    Box(modifier.background(Tl.raised), contentAlignment = Alignment.Center) {
        val b = bmp
        if (b != null) {
            Image(
                b, contentDescription = "Photo", contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize(),
                colorFilter = if (dim) ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(0.35f) }) else null,
            )
        } else {
            Muted(if (ready) "" else "Photo on its way over Wi-Fi", size = 12)
        }
    }
}

@Composable
internal fun StatusTag(l: JSONObject, modifier: Modifier = Modifier) {
    val (text, bg, fg) = when {
        l.optBoolean("expired") -> Triple("RAN OUT", Tl.warnBg, Tl.warnText)
        l.optString("status") == "sold" -> Triple(if (l.has("job") && !l.isNull("job")) "FILLED" else "SOLD", Tl.maple, Color.White)
        else -> return
    }
    Text(
        text, color = fg, fontSize = 11.sp, fontWeight = FontWeight.Bold, letterSpacing = 1.sp,
        modifier = modifier.clip(RoundedCornerShape(8.dp)).background(bg).padding(horizontal = 8.dp, vertical = 3.dp),
    )
}

@Composable
private fun ListingCard(l: JSONObject, showOwner: Boolean, onOpen: () -> Unit) {
    val photos = l.getJSONArray("photos")
    val ready = l.getJSONArray("photos_ready")
    val dim = l.optString("status") == "sold" || l.optBoolean("expired")
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Tl.surface)
            .border(1.dp, Tl.line, RoundedCornerShape(16.dp)),
    ) {
        Column(Modifier.clickable(onClickLabel = "Open listing", onClick = onOpen)) {
            Box(Modifier.fillMaxWidth().aspectRatio(4f / 3f)) {
                if (photos.length() > 0) {
                    ListingPhoto(photos.getJSONObject(0).getString("hash"), ready.optBoolean(0), dim, Modifier.fillMaxSize())
                }
                StatusTag(l, Modifier.align(Alignment.TopStart).padding(8.dp))
                if (l.optJSONObject("app") != null) {
                    Text(
                        "APP", color = Color(0xFF06201D), fontSize = 11.sp, fontWeight = FontWeight.ExtraBold,
                        modifier = Modifier.align(Alignment.TopEnd).padding(8.dp).clip(RoundedCornerShape(8.dp)).background(Tl.teal).padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
                if (photos.length() > 1) {
                    Text(
                        "${photos.length()} photos", color = Color.White, fontSize = 11.sp,
                        modifier = Modifier.align(Alignment.BottomEnd).padding(6.dp).clip(RoundedCornerShape(8.dp))
                            .background(Color(0x99000000)).padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
            }
            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(l.getString("price"), fontFamily = Serif, fontWeight = FontWeight.Bold, fontSize = 18.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(l.getString("title"), color = Tl.soft, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                FlagChip(l)
                val offer = l.optJSONObject("my_offer")
                val waiting = l.optInt("offers_waiting")
                when {
                    l.optBoolean("mine") && waiting > 0 -> Tag("$waiting offer${if (waiting == 1) "" else "s"} waiting", Tl.mapleTint, Tl.mapleText)
                    offer?.optString("status") == "pending" -> Tag("Your offer is waiting", Tl.mapleTint, Tl.mapleText)
                    offer?.optString("status") == "agreed" -> Tag("You bought this", Tl.greenTint, Tl.green)
                }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Muted(if (l.optBoolean("mine")) "You" else l.optString("seller_name"), size = 12, maxLines = 1)
                    RepChips(l.optJSONObject("seller_rep"), compact = true)
                    l.optJSONObject("wallet")?.let { w ->
                        Spacer(Modifier.weight(1f))
                        Text(
                            w.optString("coin"), color = Tl.muted, fontSize = 11.sp, maxLines = 1,
                            modifier = Modifier.border(1.dp, Tl.line3, RoundedCornerShape(8.dp)).padding(horizontal = 6.dp, vertical = 1.dp),
                        )
                    }
                }
            }
        }
        if (showOwner && l.optBoolean("mine")) {
            HorizontalDivider(color = Tl.line)
            Column(Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Muted(if (l.optBoolean("expired")) "Ran out: renew it to put it back up" else "${daysLeft(l.optLong("expires_at"))} days left", size = 12)
                OwnerActions(l, compact = true)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun OwnerActions(l: JSONObject, compact: Boolean, after: () -> Unit = {}) {
    val scope = rememberCoroutineScope()
    val expired = l.optBoolean("expired")
    val status = l.optString("status")
    fun act(action: String, say: String) {
        scope.launch {
            if (app.call { it.updateListing(l.getString("id"), action) } != null) {
                app.toasts.tryEmit(say)
                app.bump()
                after()
            }
        }
    }
    val pad = if (compact) PaddingValues(horizontal = 10.dp, vertical = 2.dp) else ButtonDefaults.ContentPadding
    val job = l.has("job") && !l.isNull("job")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (!expired && status == "listed") {
            TlButton(
                onClick = { act("sold", if (job) "Marked filled. Everyone nearby will see it." else "Marked sold. Everyone nearby will see it.") }, contentPadding = pad,
            ) { Text(if (job) "Mark filled" else "Mark sold") }
        }
        if (!expired && status == "sold") {
            OutlinedButton(onClick = { act("listed", if (job) "You're hiring again." else "It's for sale again.") }, contentPadding = pad) { Text(if (job) "Still hiring" else "Still for sale", color = Tl.soft) }
        }
        OutlinedButton(onClick = { act("renew", "Renewed for another 30 days.") }, contentPadding = pad) {
            Text(if (expired) "Renew for 30 days" else "Renew", color = Tl.soft)
        }
        OutlinedButton(onClick = { act("remove", "Taken down.") }, contentPadding = pad) { Text("Take down", color = Tl.mapleText) }
    }
}

@Composable
internal fun WalletBlock(w: JSONObject, title: String? = null, note: String? = null, copied: String? = null) {
    val ctx = LocalContext.current
    val address = w.getString("address")
    var qr by remember(address) { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(address) { qr = app.call { JSONObject(it.walletQr(address)) } }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Tl.panel)
            .border(1.dp, Tl.line, RoundedCornerShape(14.dp)).padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(title ?: "Pay with ${w.optString("coin")}", fontWeight = FontWeight.Bold, modifier = Modifier.fillMaxWidth())
        qr?.let { Qr(it.optInt("width"), it.optString("cells"), sizeDp = 180) }
        Text(
            address, fontFamily = FontFamily.Monospace, fontSize = 13.sp,
            modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(Tl.surface).padding(8.dp),
        )
        OutlinedButton(onClick = {
            val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            cm.setPrimaryClip(ClipData.newPlainText("Wallet address", address))
            app.toasts.tryEmit(copied ?: "Address copied. Check it against the seller's before you pay.")
        }) { Text("Copy address", color = Tl.soft) }
        Muted(note ?: "Treeline never handles money. Check this address with the seller in a message before you pay: payments can't be undone.", size = 12)
    }
}

@Composable
private fun ListingDialog(l: JSONObject, close: () -> Unit, openTerms: () -> Unit, openDm: (Thread) -> Unit) {
    val scope = rememberCoroutineScope()
    val photos = l.getJSONArray("photos")
    val ready = l.getJSONArray("photos_ready")
    val mine = l.optBoolean("mine")
    val canMessage = l.optBoolean("can_message")
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(0.94f).clip(RoundedCornerShape(20.dp)).background(Tl.solid)
                .verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            // The dialog is 94% of the screen less its padding; one photo fills
            // it, several show the next one peeking in.
            val inner = (androidx.compose.ui.platform.LocalConfiguration.current.screenWidthDp * 0.94f - 32f).dp
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (i in 0 until photos.length()) {
                    Box(Modifier.width(if (photos.length() == 1) inner else inner * 0.85f).aspectRatio(4f / 3f).clip(RoundedCornerShape(12.dp))) {
                        ListingPhoto(photos.getJSONObject(i).getString("hash"), ready.optBoolean(i), false, Modifier.fillMaxSize())
                    }
                }
            }
            Row(verticalAlignment = Alignment.Top) {
                Column(Modifier.weight(1f)) {
                    Text(l.getString("price"), fontFamily = Serif, fontWeight = FontWeight.Bold, fontSize = 26.sp)
                    Text(l.getString("title"), fontFamily = Serif, fontSize = 20.sp, color = Tl.heading)
                }
                StatusTag(l)
            }
            FlagWarning(l)
            l.optString("text").takeIf { it.isNotEmpty() }?.let { Text(it, fontFamily = Serif, fontSize = 16.sp, lineHeight = 23.sp) }
            l.optJSONObject("app")?.let { AppSection(it) }
            HorizontalDivider(color = Tl.line)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Avatar(if (mine) "You" else l.optString("seller_name"), l.getString("seller"))
                Column(Modifier.weight(1f)) {
                    Text(if (mine) "You" else l.optString("seller_name"), fontWeight = FontWeight.SemiBold)
                    val hops = l.optInt("hops")
                    val trail = if (mine) "" else if (hops == 0) " · straight from them" else " · walked here through $hops ${if (hops == 1) "person" else "people"}"
                    val left = if (l.optBoolean("expired")) "ran out" else "${daysLeft(l.optLong("expires_at"))} days left"
                    Muted("Listed ${clock(l.optLong("listed_at"))} · $left$trail", size = 12)
                }
            }
            HorizontalDivider(color = Tl.line)
            if (!mine) l.optJSONObject("seller_rep")?.let { RepBlock(it, l.optString("seller_name")) }
            l.optJSONObject("wallet")?.let { WalletBlock(it) }
            if (!mine && l.optString("status") == "listed") {
                Caution("Message the seller to check it's still available before you travel or pay. Meet somewhere public and see the item first.")
            }
            if (!mine) BuyBox(l, openTerms, close)
            if (mine) {
                OwnerActions(l, compact = false, after = close)
            } else {
                TlButton(
                    onClick = {
                        scope.launch {
                            app.call { JSONObject(it.messageSeller(l.getString("id"))) }?.let { s ->
                                openDm(Thread("dm", s.getString("id"), s.optString("name"), "Hi! Is your ${l.getString("title")} still available?"))
                            }
                        }
                    },
                    enabled = canMessage,
                    modifier = Modifier.fillMaxWidth(),
                ) { Text("Message the seller") }
                if (!canMessage) {
                    Muted("You can't message this seller yet: their chat keys haven't reached this phone. They come with the listing when it's renewed, or when the seller is nearby.", size = 12)
                }
                FlagButton(l, after = close)
            }
            TextButton(onClick = close, modifier = Modifier.align(Alignment.End)) { Text("Close", color = Tl.soft) }
        }
    }
}

/** The form for putting something up for sale. `done(true)` once it's up. */
@Composable
private fun SellDialog(sellApp: JSONObject?, done: (Boolean) -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val photos = remember { mutableStateListOf<JSONObject>() }
    var title by remember { mutableStateOf("") }
    var price by remember { mutableStateOf("") }
    var text by remember { mutableStateOf("") }
    var wantWallet by remember { mutableStateOf(false) }
    var coin by remember { mutableStateOf("") }
    var address by remember { mutableStateOf("") }
    var qr by remember { mutableStateOf<JSONObject?>(null) }
    var qrProblem by remember { mutableStateOf<String?>(null) }
    var posting by remember { mutableStateOf(false) }
    val appPerms = sellApp?.optJSONArray("permissions")?.objects() ?: emptyList()
    val reasons = remember(sellApp) { mutableStateListOf<String>().apply { repeat(appPerms.size) { add("") } } }
    var instructions by remember(sellApp) { mutableStateOf("") }
    LaunchedEffect(sellApp) { sellApp?.optString("label")?.takeIf { it.isNotEmpty() && it != "null" && title.isEmpty() }?.let { title = it } }

    fun addPhoto(uri: Uri) {
        scope.launch {
            val name = displayName(ctx, uri, "photo.jpg")
            val bytes = withContext(Dispatchers.IO) {
                try { ctx.contentResolver.openInputStream(uri)?.use { readAtMost(it, MAX_ATTACH_BYTES) } } catch (e: Exception) { null }
            }
            when {
                bytes == null -> app.toasts.tryEmit("Couldn't read that picture.")
                bytes.size > MAX_ATTACH_BYTES -> app.toasts.tryEmit("That picture is over 25 MB.")
                else -> {
                    app.toasts.tryEmit("Shield is checking it…")
                    app.call { it.attach(name, bytes) }?.let {
                        val m = JSONObject(it)
                        when {
                            m.optString("kind") != "image" -> app.toasts.tryEmit("Listings take pictures only.")
                            photos.any { p -> p.getString("hash") == m.getString("hash") } -> app.toasts.tryEmit("That photo is already there.")
                            else -> photos.add(m)
                        }
                    }
                }
            }
        }
    }
    val gallery = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? -> uri?.let(::addPhoto) }

    // The QR buyers will see, drawn as the address is typed.
    LaunchedEffect(address) {
        delay(250)
        val a = address.trim()
        if (a.isEmpty()) { qr = null; qrProblem = null; return@LaunchedEffect }
        // Asked directly (not through app.call) so a bad address shows here
        // under the box instead of as a pop-up message.
        val r = withContext(Dispatchers.IO) { runCatching { app.engine.walletQr(a) } }
        r.onSuccess { qr = JSONObject(it); qrProblem = null }
            .onFailure { qr = null; qrProblem = "That doesn't look like a wallet address." }
    }

    Dialog(onDismissRequest = { if (!posting) done(false) }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(0.96f).clip(RoundedCornerShape(20.dp)).background(Tl.solid)
                .verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(if (sellApp != null) "Sell an app" else "Sell something", fontFamily = Serif, fontSize = 22.sp, color = Tl.heading)
            if (sellApp != null) {
                AppFacts(sellApp)
                Text("What it may do (${appPerms.size})", fontWeight = FontWeight.SemiBold)
                Muted("Read from the app itself by Shield. Buyers see each one with your reason, and risky ones are flagged. The app can't be listed without a reason for every one.", size = 12)
                appPerms.forEachIndexed { i, p ->
                    Column(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Tl.surface)
                            .border(1.dp, if (p.isNull("risk")) Tl.line else Tl.warnLine, RoundedCornerShape(10.dp)).padding(10.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(p.optString("short"), fontFamily = FontFamily.Monospace, fontSize = 13.sp)
                        if (!p.isNull("risk")) Text("⚠ ${p.optString("risk")}", color = Tl.warnText, fontSize = 12.sp)
                        OutlinedTextField(
                            reasons[i], { reasons[i] = it.take(300) }, placeholder = { Text("Why does the app need this? (required)") },
                            modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
                        )
                    }
                }
                OutlinedTextField(
                    instructions, { instructions = it.take(3000) }, label = { Text("How to install and use it (required)") },
                    minLines = 3, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
                )
                Muted("Add 1 to 4 screenshots below. The app travels locked: nobody can open it until you accept a buyer's offer, then it unlocks on their phone and Shield checks it again.", size = 12)
            }
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                photos.forEachIndexed { i, m ->
                    Box(Modifier.size(96.dp).clip(RoundedCornerShape(12.dp))) {
                        ListingPhoto(m.getString("hash"), true, false, Modifier.fillMaxSize())
                        IconButton(
                            onClick = { photos.removeAt(i) },
                            modifier = Modifier.align(Alignment.TopEnd).padding(2.dp).size(32.dp).clip(CircleShape).background(Color(0x99000000)),
                        ) { Icon(Icons.Filled.Close, contentDescription = "Remove this photo", tint = Color.White) }
                    }
                }
                if (photos.size < 4) {
                    Column(
                        Modifier.size(96.dp).clip(RoundedCornerShape(12.dp)).border(1.dp, Tl.line3, RoundedCornerShape(12.dp))
                            .clickable(onClickLabel = "Add a photo") {
                                gallery.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                            },
                        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center,
                    ) {
                        Icon(Icons.Filled.Add, contentDescription = null, tint = Tl.green)
                        Text(if (photos.isEmpty()) "Add a photo" else "Add another", fontSize = 12.sp, color = Tl.soft)
                        Muted("${photos.size} of 4", size = 11)
                    }
                }
            }
            OutlinedTextField(title, { title = it.take(80) }, label = { Text("What is it?") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(price, { price = it.take(24) }, label = { Text("Price") }, placeholder = { Text("$40, Free, Trade…") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(
                text, { text = it.take(1000) }, label = { Text("Description") },
                placeholder = { Text("Condition, size, where to pick it up…") },
                supportingText = { Text("${text.length} / 1000") },
                minLines = 3, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
            )
            Row(Modifier.clickable { wantWallet = !wantWallet }, verticalAlignment = Alignment.CenterVertically) {
                Checkbox(wantWallet, { wantWallet = it }, colors = CheckboxDefaults.colors(checkedColor = Tl.green))
                Text("Take crypto? Add a wallet address", color = Tl.soft)
            }
            if (wantWallet) {
                Muted("Buyers see your address as text and as a QR code drawn on their own phone. Treeline never handles the money.", size = 12)
                OutlinedTextField(coin, { coin = it.take(20) }, label = { Text("Coin") }, placeholder = { Text("Bitcoin, ETH, Monero…") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
                OutlinedTextField(
                    address, { address = it.take(150) }, label = { Text("Wallet address") }, singleLine = true,
                    textStyle = androidx.compose.ui.text.TextStyle(fontFamily = FontFamily.Monospace, fontSize = 13.sp),
                    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii),
                    modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
                )
                qr?.let {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Qr(it.optInt("width"), it.optString("cells"), sizeDp = 120)
                        Muted("This is what buyers will scan. Check it with your own wallet app.", size = 12)
                    }
                }
                qrProblem?.let { Text(it, color = Tl.amber, fontSize = 13.sp) }
            }
            Muted("Shield checks every photo. Up for 30 days, then renew it if it hasn't sold.", size = 12)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.align(Alignment.End)) {
                TextButton(onClick = { done(false) }, enabled = !posting) { Text("Cancel", color = Tl.soft) }
                TlButton(
                    onClick = {
                        if (photos.isEmpty()) { app.toasts.tryEmit(if (sellApp != null) "Add at least one screenshot." else "Add at least one photo."); return@Button }
                        posting = true
                        scope.launch {
                            val hashes = photos.map { p -> p.getString("hash") }
                            val c = coin.takeIf { wantWallet && it.isNotBlank() }
                            val a = address.takeIf { wantWallet && it.isNotBlank() }
                            val ok = app.call {
                                if (sellApp != null) it.publishAppListing(title, text, price, hashes, c, a, reasons.toList(), instructions)
                                else it.publishListing(title, text, price, hashes, c, a)
                            } != null
                            posting = false
                            if (ok) {
                                app.toasts.tryEmit("It's up for sale. It reaches people as they come into range.")
                                app.bump()
                                done(true)
                            }
                        }
                    },
                    enabled = !posting && title.isNotBlank() && price.isNotBlank(),
                ) { Text(if (posting) "Putting it up…" else "Put it up") }
            }
        }
    }
}


// ---------- Deals, reputation and the terms ----------

@Composable
internal fun Tag(text: String, bg: Color, fg: Color) {
    Text(text, color = fg, fontSize = 11.sp, modifier = Modifier.padding(top = 4.dp).clip(RoundedCornerShape(8.dp)).background(bg).padding(horizontal = 8.dp, vertical = 2.dp))
}

@Composable
internal fun Caution(text: String) {
    Text(
        text, color = Tl.warnText, fontSize = 13.sp, lineHeight = 18.sp,
        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Tl.warnBg)
            .border(1.dp, Tl.warnLine, RoundedCornerShape(10.dp)).padding(10.dp),
    )
}

/** 👍 good · 👎 bad from rated deals (each person once). */
@Composable
internal fun RepChips(rep: JSONObject?, compact: Boolean) {
    val good = rep?.optInt("good") ?: 0
    val bad = rep?.optInt("bad") ?: 0
    if (good == 0 && bad == 0) {
        if (!compact) Muted("No rated deals yet", size = 12)
        return
    }
    val desc = "$good good, $bad bad from rated deals"
    Row(Modifier.semantics { contentDescription = desc }, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (good > 0) Text("👍 $good", fontSize = 12.sp, color = Tl.green)
        if (bad > 0) Text("👎 $bad", fontSize = 12.sp, color = Tl.mapleText, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
internal fun RepBlock(rep: JSONObject, who: String) {
    val good = rep.optInt("good")
    val bad = rep.optInt("bad")
    val trusted = rep.optInt("good_trusted") + rep.optInt("bad_trusted")
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.panel)
            .border(1.dp, if (bad > good) Tl.warnLine else Tl.line, RoundedCornerShape(12.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text("$who's reputation", fontWeight = FontWeight.SemiBold)
        Muted(
            if (good + bad == 0) "No rated deals yet"
            else "$good good · $bad bad" + if (trusted > 0) " · $trusted from people vouched for" else " · none yet from people vouched for",
            size = 12,
        )
        val notes = rep.optJSONArray("notes")
        if (notes != null) for (n in notes.objects()) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(if (n.optBoolean("good")) "👍" else "👎")
                Column {
                    Text("“${n.optString("note")}”", fontSize = 14.sp)
                    Muted(n.optString("by"), size = 11)
                }
            }
        }
        if (bad > good) Text("More people had a bad deal with them than a good one. Take extra care.", color = Tl.amber, fontSize = 13.sp)
        if (good + bad > 0 && trusted == 0) Muted("None of these are from people you've vouched for. Ratings from strangers are easy to fake with made-up accounts, so weigh them lightly.", size = 12)
    }
}

/** "I understand all sales are final", with the terms a tap away. */
@Composable
private fun FinalBox(checked: Boolean, set: (Boolean) -> Unit, openTerms: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable { set(!checked) }, verticalAlignment = Alignment.Top) {
        Checkbox(checked, set, colors = CheckboxDefaults.colors(checkedColor = Tl.green))
        Column(Modifier.padding(top = 12.dp)) {
            Text("I understand all sales are final: no refunds, returns or cancellations through Treeline.", fontSize = 13.sp, color = Tl.soft)
            Text("Market terms", color = Tl.green, fontSize = 13.sp, modifier = Modifier.clickable(onClickLabel = "Read the Market terms", onClick = openTerms).padding(vertical = 4.dp))
        }
    }
}

@Composable
private fun MarketNotice(openTerms: () -> Unit) {
    var more by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.warnBg)
            .border(1.dp, Tl.warnLine, RoundedCornerShape(12.dp))
            .clickable(onClickLabel = if (more) "Show less" else "Show more") { more = !more }
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Check it's still available before you travel or pay.", color = Tl.warnText, fontWeight = FontWeight.SemiBold, fontSize = 13.sp, modifier = Modifier.weight(1f))
            Text(if (more) "Less" else "More", color = Tl.warnText, fontSize = 12.sp, modifier = Modifier.padding(start = 8.dp))
        }
        if (more) {
            Text("Things for sale nearby. Meet somewhere public and see the item first. Treeline isn't part of any sale and never handles money. All sales are final.", color = Tl.warnText, fontSize = 13.sp)
            Text("Read the Market terms", color = Tl.warnText, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.clickable(onClick = openTerms).padding(vertical = 4.dp))
        }
    }
}

@Composable
private fun TermsDialog(close: () -> Unit) {
    androidx.compose.material3.AlertDialog(
        onDismissRequest = close,
        containerColor = Tl.solid,
        title = { Text("Market terms", fontFamily = Serif) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                for ((h, b) in MARKET_TERMS) {
                    Text(h, fontWeight = FontWeight.Bold, fontSize = 14.sp)
                    Text(b, fontSize = 14.sp, lineHeight = 20.sp)
                }
                Muted("The full terms are in section 14 of Treeline's license. Rights the law says can't be signed away aren't affected.", size = 12)
            }
        },
        confirmButton = { TextButton(onClick = close) { Text("OK", color = Tl.green) } },
    )
}

private val MARKET_TERMS = listOf(
    "Apps are the seller's responsibility." to "Shield checks every app for hidden programs and tricks, reads its permissions, and requires a reason for each, but no check can promise an app is harmless. Sellers must have the right to sell their app and describe honestly what it does. Install apps at your own risk, and only if the permissions make sense to you.",
    "We're not part of any sale." to "Treeline only carries listings, messages, offers and ratings between devices. Its owner isn't the buyer, the seller, an agent or an escrow, doesn't check items or people, and guarantees nothing listed.",
    "We never handle money." to "Payments, crypto included, go directly between buyer and seller at their own risk. Crypto payments usually can't be undone: check the address with the seller before you pay.",
    "All sales are final." to "When the seller accepts a buyer's offer, the sale is agreed between them on the buyer's terms. Both confirm they understand all sales are final. There are no refunds, returns, exchanges or cancellations through Treeline; any dispute is between buyer and seller.",
    "Listings and ratings come from users." to "A \"SOLD\" mark or a good reputation is not a promise by Treeline. Reputations are counted on your device from ratings after agreed deals and can be incomplete or gamed.",
    "You're responsible for what you sell." to "Have the right to sell it, describe it honestly, and follow the law (including taxes). Nothing illegal, stolen, dangerous, recalled, counterfeit or regulated.",
    "Meet safely." to "Check it's still available first, meet somewhere public, and see the item before paying.",
)

/** The buyer's side of agreeing: terms, "all sales are final", send. */
@Composable
private fun BuyBox(l: JSONObject, openTerms: () -> Unit, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    val offer = l.optJSONObject("my_offer")
    val box = Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.greenTint).padding(12.dp)
    when {
        offer?.optString("status") == "pending" -> Column(box, verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("Your offer is waiting for the seller", fontWeight = FontWeight.SemiBold)
            Muted("“${offer.optString("terms")}”", size = 13)
            OutlinedButton(onClick = {
                scope.launch {
                    if (app.call { it.withdrawOffer(offer.getString("id")) } != null) { app.toasts.tryEmit("Offer taken back."); app.bump(); close() }
                }
            }) { Text("Take it back", color = Tl.soft) }
        }
        offer?.optString("status") == "agreed" -> Column(box) {
            Text("You bought this.", fontWeight = FontWeight.SemiBold)
            Muted("Agreed: “${offer.optString("terms")}”. Rate the deal in Deals once it's done.", size = 13)
        }
        l.optString("status") != "listed" || l.optBoolean("expired") -> {}
        else -> {
            var terms by remember { mutableStateOf("") }
            var okFinal by remember { mutableStateOf(false) }
            var sending by remember { mutableStateOf(false) }
            Column(box, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Agree to buy", fontWeight = FontWeight.SemiBold)
                Muted("Write what you've agreed with the seller: the price, when and where. They accept or decline.", size = 12)
                OutlinedTextField(
                    terms, { terms = it.take(200) }, placeholder = { Text("e.g. ${l.optString("price")}, cash, pick up Saturday 10 am") },
                    minLines = 2, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
                )
                FinalBox(okFinal, { okFinal = it }, openTerms)
                TlButton(
                    onClick = {
                        if (!okFinal) { app.toasts.tryEmit("Tick “all sales are final” first."); return@Button }
                        sending = true
                        scope.launch {
                            val ok = app.call { it.offerToBuy(l.getString("id"), terms, true) } != null
                            sending = false
                            if (ok) { app.toasts.tryEmit("Offer sent. You'll hear when the seller answers."); app.bump(); close() }
                        }
                    },
                    enabled = !sending && terms.isNotBlank() && l.optBoolean("can_message"),
                    modifier = Modifier.align(Alignment.End),
                ) { Text("Send offer") }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DealCard(d: JSONObject, openTerms: () -> Unit, message: () -> Unit) {
    val scope = rememberCoroutineScope()
    val id = d.getString("id")
    val buying = d.optBoolean("buying")
    val status = d.optString("status")
    val other = d.optString("other_name")
    val who = when (status) {
        "agreed" -> if (buying) "Bought from $other" else "Sold to $other"
        "pending" -> if (buying) "Buying from $other" else "$other wants to buy"
        else -> if (buying) "Your offer to $other" else "Offer from $other"
    }
    val label = when (status) { "pending" -> "Waiting for an answer"; "agreed" -> "Agreed · final"; "declined" -> "Declined"; "withdrawn" -> "Taken back"; else -> status }
    fun run(say: String, block: (uniffi.treeline_ffi.Treeline) -> Any) {
        scope.launch { if (app.call(block) != null) { app.toasts.tryEmit(say); app.bump() } }
    }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Tl.surface)
            .border(1.dp, if (status == "pending") Tl.green else Tl.line, RoundedCornerShape(16.dp)).padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.Top) {
            Column(Modifier.weight(1f)) {
                Text(d.optString("title"), fontFamily = Serif, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                Muted("$who · ${clock(d.optLong("offered_at"))}", size = 12)
            }
            Text(
                label, fontSize = 11.sp, fontWeight = FontWeight.Bold,
                color = if (status == "agreed") Color.White else Tl.soft,
                modifier = Modifier.clip(RoundedCornerShape(8.dp)).background(if (status == "agreed") Tl.maple else Tl.raised).padding(horizontal = 8.dp, vertical = 3.dp),
            )
        }
        Text("Terms: ${d.optString("terms")}", fontSize = 15.sp)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Muted("$other:", size = 12)
            RepChips(d.optJSONObject("other_rep"), compact = false)
        }
        d.optString("why").takeIf { it.isNotEmpty() && it != "null" }?.let { Muted("“$it”", size = 13) }
        if (!buying && status == "pending") {
            var okFinal by remember(id) { mutableStateOf(false) }
            var why by remember(id) { mutableStateOf("") }
            Caution("Accepting marks it SOLD for everyone and turns down any other offers. Make sure you've agreed these terms with them.")
            FinalBox(okFinal, { okFinal = it }, openTerms)
            OutlinedTextField(why, { why = it.take(140) }, placeholder = { Text("Reason, if you decline (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = { run("Declined. They'll hear it's still yours.") { it.answerOffer(id, false, false, why) } }) { Text("Decline", color = Tl.soft) }
                TlButton(
                    onClick = {
                        if (!okFinal) app.toasts.tryEmit("Tick “all sales are final” first.")
                        else run("Agreed. It's marked SOLD for everyone.") { it.answerOffer(id, true, true, "") }
                    },
                ) { Text("Accept: sold") }
            }
        }
        if (buying && status == "pending") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Muted("The seller hasn't answered yet.", size = 12)
                Spacer(Modifier.weight(1f))
                OutlinedButton(onClick = { run("Offer taken back.") { it.withdrawOffer(id) } }) { Text("Take it back", color = Tl.soft) }
            }
        }
        val appInfo = d.optJSONObject("app")
        if (appInfo != null && status == "agreed") {
            if (!buying) {
                Muted("The key to your app went to them with your yes. It unlocks on their phone when the app reaches them over Wi-Fi, so stay in range a while if you can.", size = 12)
            } else when (appInfo.optString("state")) {
                "ready" -> AppReady(id, appInfo)
                "problem" -> Caution("The app arrived but Shield refused it: ${appInfo.optString("problem")}. Don't install anything the seller sends another way; message them, and rate the deal.")
                "no_key" -> Muted("Waiting for the seller's key to unlock the app…", size = 12)
                else -> Muted("Getting the app from the seller: it comes over Wi-Fi when you're near them, or near someone who has it.", size = 12)
            }
        }
        if (status == "agreed") {
            HorizontalDivider(color = Tl.line)
            val mine = d.optJSONObject("my_rating")
            var note by remember(id) { mutableStateOf(mine?.optString("note") ?: "") }
            Muted(
                if (mine != null) "You said: ${if (mine.optBoolean("good")) "👍 good" else "👎 bad"} (you can change it)" else "How did it go with $other?",
                size = 13,
            )
            OutlinedTextField(note, { note = it.take(140) }, placeholder = { Text("A few words (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TlButton(
                    onClick = { run("Thanks. Your rating travels to people nearby.") { it.rateDeal(id, true, note) } },
                ) { Text("👍 Good") }
                OutlinedButton(onClick = { run("Thanks. Your rating travels to people nearby.") { it.rateDeal(id, false, note) } }) { Text("👎 Bad", color = Tl.soft) }
            }
            d.optJSONObject("their_rating")?.let { r ->
                Muted("$other said: ${if (r.optBoolean("good")) "👍 good" else "👎 bad"}${r.optString("note").takeIf { it.isNotEmpty() }?.let { " · “$it”" } ?: ""}", size = 12)
            }
        }
        // Wraps on a narrow phone: names can be long.
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            d.optString("receipt").takeIf { it.isNotEmpty() && it != "null" }?.let {
                var showReceipt by remember { mutableStateOf(false) }
                OutlinedButton(onClick = { showReceipt = true }) { Text("Receipt", color = Tl.soft) }
                if (showReceipt) ReceiptDialog(id) { showReceipt = false }
            }
            TextButton(onClick = message) { Text("Message ${other.substringBefore(" ~")}", color = Tl.green, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
    }
}

/** An agreed deal's receipt, with a button to save it to Downloads. */
@Composable
private fun ReceiptDialog(offer: String, close: () -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var r by remember { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(offer) { r = app.call { JSONObject(it.receipt(offer)) } ?: run { close(); null } }
    val rec = r ?: return
    @Composable
    fun Line(k: String, v: String, mono: Boolean = false) {
        Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(k, color = Tl.soft, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, modifier = Modifier.width(104.dp))
            Text(v, fontSize = 14.sp, fontFamily = if (mono) FontFamily.Monospace else null, modifier = Modifier.weight(1f))
        }
        HorizontalDivider(color = Tl.line)
    }
    fun person(name: String?, id: String) = listOfNotNull(name?.takeIf { it.isNotEmpty() && it != "null" }, "ID $id").joinToString("\n")
    fun opt(k: String) = rec.optString(k).takeIf { !rec.isNull(k) && it.isNotEmpty() }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(0.94f).clip(RoundedCornerShape(18.dp)).background(Tl.surface).verticalScroll(rememberScrollState()).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text("Receipt", fontFamily = Serif, fontSize = 24.sp, color = Tl.heading)
            Muted("A sale agreed in Treeline Market · No. ${rec.optString("number")}", size = 13)
            if (rec.optBoolean("verified")) {
                Text("✓ Signed by both: the buyer signed the offer and the seller signed their acceptance.", fontSize = 13.sp, modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Tl.greenTint).padding(10.dp))
            } else {
                Caution("The signatures on this deal didn't check out. Don't rely on this receipt.")
            }
            Column {
                Line("Item", rec.optString("title"))
                opt("app")?.let { Line("App", it, mono = true) }
                opt("price")?.let { Line("Asking price", it) }
                Line("Agreed terms", "“${rec.optString("terms")}”\nIn the buyer's words, as sent with the offer.")
                Line("Payment", rec.optString("payment") + (opt("coin")?.let { " The seller's listing accepted $it." } ?: ""))
                Line("Seller", person(opt("seller_name"), rec.optString("seller_id")))
                Line("Buyer", person(opt("buyer_name"), rec.optString("buyer_id")))
                Line("Offer made", rec.optString("offered"))
                Line("Agreed", rec.optString("agreed"))
            }
            Text("Deal fingerprint: ${rec.optString("fingerprint")}", fontFamily = FontFamily.Monospace, fontSize = 11.sp, color = Tl.soft)
            Muted(rec.optString("notice"), size = 12)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End)) {
                TextButton(onClick = close) { Text("Close", color = Tl.soft) }
                TlButton(
                    onClick = {
                        scope.launch {
                            val name = "Treeline receipt ${rec.optString("number")}.html"
                            val tmp = java.io.File(ctx.cacheDir, "receipt-out").apply { mkdirs() }.let { java.io.File(it, name) }
                            if (app.call { it.saveReceipt(offer, tmp.absolutePath) } == null) return@launch
                            val ok = withContext(Dispatchers.IO) { saveToDownloads(ctx, tmp, name, "text/html") }
                            tmp.delete()
                            app.toasts.tryEmit(if (ok) "Receipt saved to Downloads. Open it to print or share it." else "Couldn't save the receipt.")
                        }
                    },
                ) { Text("Save receipt") }
            }
        }
    }
}


// ---------- The app store ----------

private val ANDROID_NAMES = listOf(21 to "5", 23 to "6", 24 to "7", 26 to "8", 28 to "9", 29 to "10", 30 to "11", 31 to "12", 33 to "13", 34 to "14", 35 to "15", 36 to "16")

private fun androidName(sdk: Int): String? = if (sdk <= 0) null else ANDROID_NAMES.lastOrNull { it.first <= sdk }?.let { "Android ${it.second}+" } ?: "API $sdk+"

@Composable
private fun AppFacts(a: JSONObject) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                "ANDROID APP", color = Color(0xFF06201D), fontSize = 11.sp, fontWeight = FontWeight.ExtraBold,
                modifier = Modifier.clip(RoundedCornerShape(8.dp)).background(Tl.teal).padding(horizontal = 7.dp, vertical = 2.dp),
            )
            Text(a.optString("label").takeIf { it.isNotEmpty() && it != "null" } ?: a.optString("package"), fontWeight = FontWeight.SemiBold)
        }
        val parts = listOfNotNull(
            a.optString("package"),
            a.optString("version_name").takeIf { it.isNotEmpty() }?.let { "v$it" },
            sizeText(a.optLong("size")),
            androidName(a.optInt("min_sdk")),
        )
        Muted(parts.joinToString(" · "), size = 12)
        Muted("Signed by certificate ${a.optString("cert")}…", size = 11)
    }
}

@Composable
private fun AppSection(a: JSONObject) {
    var how by remember { mutableStateOf(false) }
    val perms = a.optJSONArray("permissions")?.objects() ?: emptyList()
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.panel)
            .border(1.dp, Tl.line, RoundedCornerShape(12.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        AppFacts(a)
        Text("What it may do (${perms.size}), and why", fontWeight = FontWeight.SemiBold)
        if (perms.isEmpty()) Muted("This app asks for no permissions.", size = 13)
        for (p in perms) {
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Tl.surface)
                    .border(1.dp, if (p.isNull("risk")) Tl.line else Tl.warnLine, RoundedCornerShape(10.dp)).padding(10.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(p.optString("short"), fontFamily = FontFamily.Monospace, fontSize = 13.sp)
                if (!p.isNull("risk")) Text("⚠ ${p.optString("risk")}", color = Tl.warnText, fontSize = 12.sp)
                p.optString("why").takeIf { it.isNotEmpty() && it != "null" }?.let { Text("“$it”", fontSize = 14.sp, color = Tl.soft) }
            }
        }
        TextButton(onClick = { how = !how }) { Text(if (how) "Hide how to install and use it" else "How to install and use it", color = Tl.green) }
        if (how) Text(a.optString("instructions"), fontSize = 14.sp, lineHeight = 20.sp)
        Muted("You get the app when the seller accepts your offer: it unlocks on your phone and Shield checks it's exactly this app, from the same signer, asking for the same permissions. Android checks it again when you install it.", size = 12)
    }
}

/** A bought app, checked by Shield: save it to Downloads to install. */
@Composable
private fun AppReady(offer: String, a: JSONObject) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var how by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.greenTint).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text("✓ Your app is here, checked by Shield", fontWeight = FontWeight.SemiBold)
        Muted("${a.optString("package")} ${a.optString("version_name").takeIf { it.isNotEmpty() }?.let { "v$it" } ?: ""} · ${sizeText(a.optLong("size"))}", size = 12)
        TlButton(
            onClick = {
                scope.launch {
                    val name = "${a.optString("package")}.apk"
                    val tmp = java.io.File(ctx.cacheDir, "app-out").apply { mkdirs() }.let { java.io.File(it, name) }
                    if (app.call { it.saveApp(offer, tmp.absolutePath) } == null) return@launch
                    val ok = withContext(Dispatchers.IO) { saveToDownloads(ctx, tmp, name) }
                    tmp.delete()
                    app.toasts.tryEmit(if (ok) "Saved to Downloads. Open it from Files to install; Android will check it too." else "Couldn't save it to Downloads.")
                }
            },
        ) { Text("Save the app to Downloads") }
        TextButton(onClick = { how = !how }) { Text(if (how) "Hide how to install and use it" else "How to install and use it", color = Tl.green) }
        if (how) Text(a.optString("instructions"), fontSize = 14.sp, lineHeight = 20.sp)
    }
}

/** Copies a file into Downloads (no storage permission needed). */
private fun saveToDownloads(ctx: Context, file: java.io.File, name: String, mime: String = "application/vnd.android.package-archive"): Boolean = runCatching {
    if (android.os.Build.VERSION.SDK_INT >= 29) {
        val values = android.content.ContentValues().apply {
            put(android.provider.MediaStore.Downloads.DISPLAY_NAME, name)
            put(android.provider.MediaStore.Downloads.MIME_TYPE, mime)
            put(android.provider.MediaStore.Downloads.RELATIVE_PATH, android.os.Environment.DIRECTORY_DOWNLOADS + "/Treeline")
        }
        val uri = ctx.contentResolver.insert(android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return false
        ctx.contentResolver.openOutputStream(uri)?.use { out -> file.inputStream().use { it.copyTo(out) } } ?: return false
        true
    } else {
        // Android 8 and 9: Treeline's own Downloads folder.
        val dir = java.io.File(ctx.getExternalFilesDir(android.os.Environment.DIRECTORY_DOWNLOADS), "Treeline").apply { mkdirs() }
        file.copyTo(java.io.File(dir, name), overwrite = true)
        true
    }
}.getOrDefault(false)
