package social.treeline.app.ui

import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.LazyColumn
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

// ---------- Jobs: work nearby. People apply by email or a message; no
// resumes, documents or money travel through Treeline. ----------

private fun JSONObject.job(): JSONObject? = if (has("job") && !isNull("job")) getJSONObject("job") else null

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun JobsScreen(openDm: (Thread) -> Unit) {
    val changes by app.changes.collectAsState()
    var tab by remember { mutableStateOf("all") }
    var onlyMet by remember { mutableStateOf(false) }
    var jobs by remember { mutableStateOf(listOf<JSONObject>()) }
    var posting by remember { mutableStateOf(false) }
    var shown by remember { mutableStateOf<JSONObject?>(null) }
    var terms by remember { mutableStateOf(false) }

    LaunchedEffect(changes, tab, onlyMet) {
        val r = if (tab == "mine") app.call { it.myListings() } else app.call { it.jobs(!onlyMet) }
        r?.let { jobs = JSONArray(it).objects().filter { j -> j.job() != null } }
        shown?.let { o -> jobs.firstOrNull { it.getString("id") == o.getString("id") }?.let { shown = it } }
    }

    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OfflineBanner()
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Jobs", style = androidx.compose.material3.MaterialTheme.typography.headlineSmall, modifier = Modifier.weight(1f))
                    TlButton(
                        onClick = { posting = true },
                    ) { Text("Post a job") }
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for ((k, label) in listOf("all" to "Nearby", "mine" to "My posts")) {
                        TlChip(label, tab == k) { tab = k }
                    }
                    if (tab == "all") TlChip("Met only", onlyMet) { onlyMet = !onlyMet }
                }
                JobsNotice { terms = true }
            }
        }
        if (jobs.isEmpty()) {
            item {
                Column(Modifier.fillMaxWidth().padding(vertical = 48.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(if (tab == "mine") "No job posts yet" else "No jobs nearby yet", fontFamily = Serif, fontSize = 20.sp, color = Tl.heading)
                    Spacer(Modifier.height(6.dp))
                    Muted(if (tab == "mine") "Post a job: what the work is, how many people, and what it pays. It travels to people nearby like a post." else "Job posts show up as people's phones and computers come into range.")
                }
            }
        }
        items(jobs, key = { "job-" + it.getString("id") }) { j -> JobCard(j, showOwner = tab == "mine") { shown = j } }
    }

    shown?.let { j -> JobDialog(j, close = { shown = null }, openTerms = { terms = true }, openDm = { t -> shown = null; openDm(t) }) }
    if (posting) PostJobDialog(openTerms = { terms = true }) { done -> posting = false; if (done) { tab = "mine"; app.bump() } }
    if (terms) JobTermsDialog { terms = false }
}

@Composable
private fun JobsNotice(openTerms: () -> Unit) {
    var more by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.warnBg).border(1.dp, Tl.warnLine, RoundedCornerShape(12.dp))
            .clickable(onClickLabel = if (more) "Show less" else "Show more") { more = !more }
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Never pay to get a job.", color = Tl.warnText, fontWeight = FontWeight.Bold, fontSize = 14.sp, modifier = Modifier.weight(1f))
            Text(if (more) "Less" else "More", color = Tl.warnText, fontSize = 12.sp, modifier = Modifier.padding(start = 8.dp))
        }
        if (more) {
            Text(
                "Work nearby. No resumes or money move through Treeline. In many places it's against the law to charge anyone a fee for hiring them or for information about jobs, and real employers don't. Don't send money, gift cards or crypto, and don't give your government ID number, bank details or ID documents until you've met the employer and have a real offer. Treeline doesn't check posts or posters.",
                color = Tl.warnText, fontSize = 13.sp, lineHeight = 18.sp,
            )
            TextButton(onClick = openTerms, contentPadding = PaddingValues(0.dp)) { Text("Read the job post terms", color = Tl.warnText) }
        }
    }
}

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
private fun JobCard(j: JSONObject, showOwner: Boolean, onOpen: () -> Unit) {
    val job = j.job() ?: return
    val dim = j.optString("status") == "sold" || j.optBoolean("expired")
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Tl.surface).border(1.dp, Tl.line, RoundedCornerShape(16.dp)),
    ) {
        Column(Modifier.clickable(onClickLabel = "Open job", onClick = onOpen).padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Tag(job.optString("category"), Tl.greenTint, Tl.soft)
                StatusTag(j)
                FlagChip(j)
            }
            Text(j.getString("title"), fontWeight = FontWeight.Bold, fontSize = 17.sp, color = if (dim) Tl.muted else Tl.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(job.optString("pay"), color = Tl.green, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            Muted(listOfNotNull(peopleText(job.optInt("people")), job.str("place"), job.str("when")).joinToString(" · "), size = 12, maxLines = 2)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Muted(if (j.optBoolean("mine")) "You" else j.optString("seller_name"), size = 12, maxLines = 1)
                RepChips(j.optJSONObject("seller_rep"), compact = true)
            }
        }
        if (showOwner && j.optBoolean("mine")) {
            HorizontalDivider(color = Tl.line)
            Column(Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Muted(if (j.optBoolean("expired")) "Ran out: renew it to put it back up" else "${daysLeft(j.optLong("expires_at"))} days left", size = 12)
                OwnerActions(j, compact = true)
            }
        }
    }
}

private fun peopleText(n: Int) = "$n ${if (n == 1) "person" else "people"} needed"

@Composable
private fun JobDialog(j: JSONObject, close: () -> Unit, openTerms: () -> Unit, openDm: (Thread) -> Unit) {
    val job = j.job() ?: return
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val photos = j.getJSONArray("photos")
    val ready = j.getJSONArray("photos_ready")
    val mine = j.optBoolean("mine")
    val canMessage = j.optBoolean("can_message")
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(0.94f).clip(RoundedCornerShape(20.dp)).background(Tl.solid).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (photos.length() > 0) {
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (i in 0 until photos.length()) {
                        Box(Modifier.width(260.dp).aspectRatio(4f / 3f).clip(RoundedCornerShape(12.dp))) {
                            ListingPhoto(photos.getJSONObject(i).getString("hash"), ready.optBoolean(i), false, Modifier.fillMaxSize())
                        }
                    }
                }
            }
            Row(verticalAlignment = Alignment.Top) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Tag(job.optString("category"), Tl.greenTint, Tl.soft)
                    Text(j.getString("title"), fontFamily = Serif, fontSize = 22.sp, color = Tl.heading)
                    Text(job.optString("pay"), fontFamily = Serif, fontWeight = FontWeight.Bold, fontSize = 22.sp)
                }
                StatusTag(j)
            }
            FlagWarning(j)
            Column {
                @Composable
                fun Fact(k: String, v: String?) {
                    if (v.isNullOrEmpty()) return
                    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
                        Text(k, color = Tl.soft, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, modifier = Modifier.width(120.dp))
                        Text(v, fontSize = 14.sp, modifier = Modifier.weight(1f))
                    }
                    HorizontalDivider(color = Tl.line)
                }
                Fact("People needed", job.optInt("people").toString())
                Fact("Where", job.str("place"))
                Fact("When", job.str("when"))
            }
            j.optString("text").takeIf { it.isNotEmpty() }?.let { Text(it, fontFamily = Serif, fontSize = 16.sp, lineHeight = 23.sp) }
            HorizontalDivider(color = Tl.line)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Avatar(if (mine) "You" else j.optString("seller_name"), j.getString("seller"))
                Column(Modifier.weight(1f)) {
                    Text(if (mine) "You" else j.optString("seller_name"), fontWeight = FontWeight.SemiBold)
                    val left = if (j.optBoolean("expired")) "ran out" else "${daysLeft(j.optLong("expires_at"))} days left"
                    Muted("Posted ${clock(j.optLong("listed_at"))} · $left", size = 12)
                }
            }
            if (!mine) j.optJSONObject("seller_rep")?.let { RepBlock(it, j.optString("seller_name")) }
            if (!mine && j.optString("status") == "listed" && !j.optBoolean("expired")) {
                Column(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.greenTint).padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text("How to apply", fontWeight = FontWeight.SemiBold)
                    Muted(if (job.str("email") != null) "Email them, or send a private message. No resumes or documents travel through Treeline." else "Send them a private message. No resumes or documents travel through Treeline.", size = 12)
                    job.str("email")?.let { email ->
                        Text(email, fontFamily = FontFamily.Monospace, fontSize = 15.sp)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            OutlinedButton(onClick = {
                                val i = android.content.Intent(android.content.Intent.ACTION_SENDTO, Uri.parse("mailto:")).apply {
                                    putExtra(android.content.Intent.EXTRA_EMAIL, arrayOf(email))
                                    putExtra(android.content.Intent.EXTRA_SUBJECT, "About your job post: ${j.getString("title")}")
                                }
                                runCatching { ctx.startActivity(i) }.onFailure { app.toasts.tryEmit("No email app found. Copy the address instead.") }
                            }) { Text("Email", color = Tl.soft) }
                            OutlinedButton(onClick = {
                                val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                cm.setPrimaryClip(ClipData.newPlainText("Email", email))
                                app.toasts.tryEmit("Email address copied.")
                            }) { Text("Copy", color = Tl.soft) }
                        }
                    }
                }
            }
            if (!mine) Caution("Never pay to get a job, and don't send your government ID number, bank details or ID documents until you've met them and have a real offer. Treeline keeps no record of anything you agree.")
            if (mine) {
                OwnerActions(j, compact = false, after = close)
            } else {
                TlButton(
                    onClick = {
                        scope.launch {
                            app.call { JSONObject(it.messageSeller(j.getString("id"))) }?.let { s ->
                                openDm(Thread("dm", s.getString("id"), s.optString("name"), "Hi! I'm interested in your job post “${j.getString("title")}”."))
                            }
                        }
                    },
                    enabled = canMessage,
                    modifier = Modifier.fillMaxWidth(),
                ) { Text("Message them") }
                if (!canMessage) Muted("You can't message them yet: their chat keys haven't reached this phone. They come with the post when it's renewed, or when they're nearby.", size = 12)
                FlagButton(j, after = close)
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Muted("Treeline isn't part of any job and holds no record of what you agree.", size = 12)
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(onClick = openTerms) { Text("Job post terms", color = Tl.green) }
                TextButton(onClick = close) { Text("Close", color = Tl.soft) }
            }
        }
    }
}

/** The form for posting a job. `done(true)` once it's up. */
@Composable
private fun PostJobDialog(openTerms: () -> Unit, done: (Boolean) -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var title by remember { mutableStateOf("") }
    var category by remember { mutableStateOf("") }
    var people by remember { mutableStateOf("1") }
    var pay by remember { mutableStateOf("") }
    var place by remember { mutableStateOf("") }
    var whenText by remember { mutableStateOf("") }
    var text by remember { mutableStateOf("") }
    var email by remember { mutableStateOf("") }
    var rules by remember { mutableStateOf(false) }
    var sending by remember { mutableStateOf(false) }
    val photos = remember { mutableStateListOf<JSONObject>() }

    fun addPhoto(uri: Uri) {
        scope.launch {
            val name = displayName(ctx, uri, "photo.jpg")
            val bytes = withContext(Dispatchers.IO) {
                try { ctx.contentResolver.openInputStream(uri)?.use { readAtMost(it, MAX_ATTACH_BYTES) } } catch (e: Exception) { null }
            }
            when {
                bytes == null -> app.toasts.tryEmit("Couldn't read that picture.")
                bytes.size > MAX_ATTACH_BYTES -> app.toasts.tryEmit("That picture is over 25 MB.")
                else -> app.call { it.attach(name, bytes) }?.let {
                    val m = JSONObject(it)
                    if (m.optString("kind") != "image") app.toasts.tryEmit("Job posts take pictures only.")
                    else if (photos.none { p -> p.getString("hash") == m.getString("hash") }) photos.add(m)
                }
            }
        }
    }
    val gallery = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? -> uri?.let(::addPhoto) }

    Dialog(onDismissRequest = { if (!sending) done(false) }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(0.94f).clip(RoundedCornerShape(20.dp)).background(Tl.solid).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text("Post a job", fontFamily = Serif, fontSize = 22.sp, color = Tl.heading)
            OutlinedTextField(title, { title = it.take(80) }, label = { Text("Job title") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(category, { category = it.take(40) }, label = { Text("Kind of work (your own words)") }, placeholder = { Text("Landscaping, Moving, Cleaning…") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(
                people, { people = it.filter(Char::isDigit).take(3) }, label = { Text("People needed") }, singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
            )
            OutlinedTextField(pay, { pay = it.take(80) }, label = { Text("Pay (required)") }, placeholder = { Text("$25/hour · $22–28/hour · $300 flat fee") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(place, { place = it.take(60) }, label = { Text("Where (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(whenText, { whenText = it.take(60) }, label = { Text("When (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(text, { text = it.take(1000) }, label = { Text("What the work is") }, minLines = 3, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            OutlinedTextField(
                email, { email = it.take(100).trim() }, label = { Text("Email to apply to (optional)") }, singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email), modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
            )
            Muted("Anyone nearby will see this address, and it travels with the post to other devices: it can't be taken back once it's out. Leave it blank to be reached only by Treeline messages.", size = 12)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                OutlinedButton(onClick = { gallery.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }, enabled = photos.size < 4) {
                    Text(if (photos.isEmpty()) "Add a photo (optional)" else "Add another", color = Tl.soft)
                }
                if (photos.isNotEmpty()) Muted("${photos.size} of 4", size = 12)
            }
            Row(Modifier.clickable { rules = !rules }, verticalAlignment = Alignment.Top) {
                Checkbox(rules, { rules = it }, colors = CheckboxDefaults.colors(checkedColor = Tl.green))
                Text(
                    "This job is real and legal, pays at least minimum wage where that applies, asks nobody for money to apply or be hired, and doesn't prefer or exclude people for their race, sex, age, religion, disability or any other ground protected by human rights law.",
                    fontSize = 13.sp, lineHeight = 18.sp, modifier = Modifier.padding(top = 12.dp),
                )
            }
            TextButton(onClick = openTerms) { Text("Job post terms", color = Tl.green) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End)) {
                TextButton(onClick = { done(false) }, enabled = !sending) { Text("Cancel", color = Tl.soft) }
                TlButton(
                    onClick = {
                        if (!rules) { app.toasts.tryEmit("Tick the box to confirm the job is real, legal and fair."); return@Button }
                        sending = true
                        scope.launch {
                            val opt = { s: String -> s.trim().takeIf { it.isNotEmpty() } }
                            val ok = app.call {
                                it.publishJob(title, text, category, (people.toIntOrNull() ?: 0).toUInt(), pay, opt(place), opt(whenText), opt(email), photos.map { p -> p.getString("hash") })
                            } != null
                            sending = false
                            if (ok) { app.toasts.tryEmit("Job posted. It travels to people nearby."); done(true) }
                        }
                    },
                    enabled = !sending,
                ) { Text(if (sending) "Posting…" else "Post the job") }
            }
        }
    }
}

@Composable
private fun JobTermsDialog(close: () -> Unit) {
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(0.94f).clip(RoundedCornerShape(20.dp)).background(Tl.solid).verticalScroll(rememberScrollState()).padding(18.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text("Job post terms", fontFamily = Serif, fontSize = 22.sp, color = Tl.heading)
            for ((h, b) in JOB_TERMS) {
                Text(h, fontWeight = FontWeight.Bold, fontSize = 15.sp)
                Text(b, fontSize = 14.sp, lineHeight = 20.sp, color = Tl.soft)
            }
            Muted("The full terms are in section 15 of Treeline's license. Rights the law says can't be signed away aren't affected.", size = 12)
            TlButton(onClick = close, modifier = Modifier.align(Alignment.End)) { Text("OK") }
        }
    }
}

private val JOB_TERMS = listOf(
    "Treeline isn't part of any job." to "It only carries job posts, messages and flags between devices. Its owner isn't an employer, recruiter, employment agency or go-between, doesn't check posts, posters, pay or working conditions, and guarantees nothing posted.",
    "Treeline holds no record of what you agree." to "Applications, interviews, offers, pay and any agreement happen between you and the other person, by email, by message or in person. Treeline has no servers and keeps no copy of any of it, so it can't confirm, enforce or settle anything you agree, and can't help recover money.",
    "No resumes or money through Treeline." to "Apply by email or a private message. Treeline never takes payment for jobs, and nobody should ask you for any. In many places it's against the law to charge someone a fee for hiring them or for information about jobs.",
    "Posters are responsible for their posts and their jobs." to "Post only real, legal work and say what it pays. Follow the employment standards, minimum wage, human rights, workplace safety and tax laws that apply. Don't prefer or exclude people for a protected characteristic such as race, sex, age, religion or disability unless it's a genuine requirement of the job.",
    "Illegal activity can be investigated and prosecuted by law enforcement." to "Scams, fraud, human trafficking, forced or unpaid labour and other crimes are reported to and pursued by police, wherever they started. Report a job scam to your local police and to your country’s fraud reporting service.",
    "Flags come from users." to "A scam flag is one person's opinion, not a finding by Treeline. A post with no flags isn't proven safe; a flagged one isn't proven a scam. Flagging honest posts to hurt someone is misuse.",
)

// ---------- Scam flags (jobs and things for sale) ----------

/** A small warning on a card when people have flagged it. */
@Composable
internal fun FlagChip(l: JSONObject) {
    val f = l.optJSONObject("flags") ?: return
    val n = f.optInt("people")
    if (n == 0) return
    val t = f.optInt("trusted")
    Tag("⚠ Flagged by $n" + if (t > 0) " ($t you trust)" else "", Tl.warnBg, Tl.warnText)
}

/** The full warning in a job or listing: how many, why, and notes. */
@Composable
internal fun FlagWarning(l: JSONObject) {
    val f = l.optJSONObject("flags") ?: return
    val n = f.optInt("people")
    if (n == 0) return
    val t = f.optInt("trusted")
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.warnBg).border(1.dp, Tl.warnLine, RoundedCornerShape(12.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            "⚠ Flagged as a possible scam by $n ${if (n == 1) "person" else "people"}" + if (t > 0) ", $t of them people you trust" else "",
            color = Tl.warnText, fontWeight = FontWeight.Bold, fontSize = 14.sp,
        )
        for (r in f.optJSONArray("reasons")?.objects() ?: emptyList()) {
            Text("• ${r.optString("reason")}" + if (n > 1) " (${r.optInt("count")})" else "", color = Tl.warnText, fontSize = 13.sp)
        }
        for (note in f.optJSONArray("notes")?.objects() ?: emptyList()) {
            Text("“${note.optString("note")}”" + if (note.optBoolean("trusted")) " · someone you trust" else "", color = Tl.warnText, fontSize = 13.sp, fontStyle = androidx.compose.ui.text.font.FontStyle.Italic)
        }
        Text(
            if (t > 0) "Flags are people's opinions; Treeline doesn't check them. Be very careful."
            else "Flags are people's opinions; Treeline doesn't check them, and none of these are from people you've vouched for. Be careful, and judge for yourself.",
            color = Tl.warnText, fontSize = 12.sp,
        )
    }
}

/** "Flag as scam" (or "Your flag ✓"), opening the flag form. */
@Composable
internal fun FlagButton(l: JSONObject, after: () -> Unit = {}) {
    var showing by remember { mutableStateOf(false) }
    val mine = l.optJSONObject("flags")?.optJSONObject("mine")
    OutlinedButton(onClick = { showing = true }, modifier = Modifier.fillMaxWidth()) {
        Text(if (mine != null) "Your flag ✓" else "Flag as a possible scam", color = Tl.mapleText)
    }
    if (showing) FlagDialog(l) { flagged -> showing = false; if (flagged) after() }
}

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
private fun FlagDialog(l: JSONObject, done: (Boolean) -> Unit) {
    val scope = rememberCoroutineScope()
    var reasons by remember { mutableStateOf(listOf<String>()) }
    LaunchedEffect(Unit) { app.call { it.flagReasons() }?.let { r -> reasons = JSONArray(r).let { a -> (0 until a.length()).map(a::getString) } } }
    val mine = l.optJSONObject("flags")?.optJSONObject("mine")
    var bits by remember { mutableStateOf(mine?.optInt("reasons") ?: 0) }
    var note by remember { mutableStateOf(mine?.optString("note") ?: "") }
    fun send(b: Int) {
        scope.launch {
            if (app.call { it.flagListing(l.getString("id"), b.toUInt(), if (b == 0) "" else note) } != null) {
                app.toasts.tryEmit(if (b == 0) "Your flag is taken back." else "Flagged. Your warning travels to people nearby with your reasons.")
                app.bump()
                done(true)
            }
        }
    }
    Dialog(onDismissRequest = { done(false) }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(0.94f).clip(RoundedCornerShape(20.dp)).background(Tl.solid).verticalScroll(rememberScrollState()).padding(18.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("Flag as a possible scam", fontFamily = Serif, fontSize = 22.sp, color = Tl.heading)
            Muted("“${l.optString("title")}” from ${l.optString("seller_name")}", size = 13)
            Text("What's wrong? Pick all that fit.", fontWeight = FontWeight.SemiBold)
            reasons.forEachIndexed { i, r ->
                val on = bits shr i and 1 == 1
                Row(Modifier.fillMaxWidth().clickable { bits = bits xor (1 shl i) }, verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(on, { bits = bits xor (1 shl i) }, colors = CheckboxDefaults.colors(checkedColor = Tl.green))
                    Text(r, fontSize = 14.sp)
                }
            }
            OutlinedTextField(note, { note = it.take(140) }, label = { Text("A few words (optional)") }, placeholder = { Text("e.g. Asked for $60 for a uniform first") }, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
            Muted("Everyone nearby sees your flag, your reasons and these words, like a rating. Flag only what you honestly believe is a scam or unsafe. If you've lost money, report it to the police and your country's fraud reporting service.", size = 12)
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                if (mine != null) TextButton(onClick = { send(0) }) { Text("Take it back", color = Tl.mapleText) }
                TextButton(onClick = { done(false) }) { Text("Cancel", color = Tl.soft) }
                TlButton(
                    onClick = { if (bits == 0) app.toasts.tryEmit("Pick at least one reason.") else send(bits) },
                ) { Text(if (mine != null) "Update" else "Flag it") }
            }
        }
    }
}

// ---------- Your wallet, for getting paid ----------

/** Your own wallet, kept on this phone only; sent from a conversation when
 * someone needs to pay you. For the People tab. */
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun MyWalletPanel() {
    val scope = rememberCoroutineScope()
    var coin by remember { mutableStateOf("") }
    var address by remember { mutableStateOf("") }
    var saved by remember { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(Unit) {
        app.call { it.myWallet() }?.let { r ->
            saved = if (r == "null") null else JSONObject(r)
            coin = saved?.optString("coin") ?: ""
            address = saved?.optString("address") ?: ""
        }
    }
    Panel {
        Text("Your wallet, for getting paid", fontWeight = FontWeight.SemiBold, color = Tl.heading)
        Muted("Kept on this phone only, never posted. When someone needs to pay you (for a job, or something you sold), send it from your conversation with them: the wallet button at the top. They see the address and a QR code drawn on their own phone.", 12)
        OutlinedTextField(coin, { coin = it.take(20) }, label = { Text("Coin") }, placeholder = { Text("Bitcoin, ETH, Monero…") }, singleLine = true, modifier = Modifier.fillMaxWidth(), colors = tlFieldColors())
        OutlinedTextField(
            address, { address = it.take(150).trim() }, label = { Text("Wallet address") }, singleLine = true,
            textStyle = androidx.compose.ui.text.TextStyle(fontFamily = FontFamily.Monospace, fontSize = 13.sp),
            modifier = Modifier.fillMaxWidth(), colors = tlFieldColors(),
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TlButton(
                onClick = {
                    scope.launch {
                        app.call { it.setMyWallet(coin, address) }?.let { r ->
                            saved = if (r == "null") null else JSONObject(r)
                            app.toasts.tryEmit(if (saved == null) "Wallet removed." else "Wallet saved on this phone.")
                        }
                    }
                },
            ) { Text("Save wallet") }
            if (saved != null) OutlinedButton(onClick = { address = ""; coin = "" }) { Text("Clear", color = Tl.soft) }
        }
        saved?.let { WalletBlock(it, "Your ${it.optString("coin")} wallet", "Kept on this phone only.", "Address copied.") }
    }
}
