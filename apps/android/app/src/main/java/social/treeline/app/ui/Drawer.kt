package social.treeline.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.People
import androidx.compose.material.icons.filled.Storefront
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.filled.Work
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.NavigationDrawerItemDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import social.treeline.app.R

/** One place in the app: Home, Messages, Voices, Market, Jobs, People. */
data class Section(val key: String, val label: String, val icon: ImageVector)

val Sections = listOf(
    Section("home", "Home", Icons.Filled.Home),
    Section("alerts", "Alerts", Icons.Filled.Warning),
    Section("messages", "Messages", Icons.Filled.Forum),
    Section("voices", "Voices", Icons.Filled.Mic),
    Section("market", "Market", Icons.Filled.Storefront),
    Section("jobs", "Jobs", Icons.Filled.Work),
    Section("people", "People", Icons.Filled.People),
)

/**
 * The menu down the left side, as in the desktop app's sidebar: the name
 * over the row of trees, the six places, the theme, the lock and the maker
 * mark. It slides in from the ☰ button and tucks away again, so the
 * screens get the phone's whole height.
 */
@Composable
fun TreelineDrawer(current: String, pick: (String) -> Unit) {
    ModalDrawerSheet(
        modifier = Modifier.width(300.dp).fillMaxHeight(),
        drawerContainerColor = Tl.solid,
        drawerContentColor = Tl.text,
        drawerShape = RoundedCornerShape(topEnd = 22.dp, bottomEnd = 22.dp),
        windowInsets = androidx.compose.foundation.layout.WindowInsets(0, 0, 0, 0),
    ) {
        Column(Modifier.fillMaxHeight().verticalScroll(rememberScrollState())) {
            // The brand, over the trees (the top of the desktop sidebar).
            Box(Modifier.fillMaxWidth().background(Tl.ground.copy(alpha = 0.6f)).statusBarsPadding()) {
                Column {
                    Row(Modifier.padding(start = 20.dp, top = 18.dp, end = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                        Image(painterResource(R.drawable.treeline_logo), contentDescription = null, modifier = Modifier.size(34.dp))
                        Spacer(Modifier.width(10.dp))
                        Wordmark(26.sp)
                    }
                    TreelineStrip(Modifier.fillMaxWidth().height(62.dp))
                }
            }
            Spacer(Modifier.height(10.dp))
            for (s in Sections) {
                NavigationDrawerItem(
                    label = { Text(s.label, fontSize = 16.sp, fontWeight = if (s.key == current) FontWeight.SemiBold else FontWeight.Medium) },
                    icon = { Icon(s.icon, contentDescription = null) },
                    selected = s.key == current,
                    onClick = { pick(s.key) },
                    // How many trusted alerts are live.
                    badge = if (s.key == "alerts" && AlertState.loudCount > 0) {
                        {
                            Text(
                                "${AlertState.loudCount}", color = androidx.compose.ui.graphics.Color.White, fontSize = 12.sp, fontWeight = FontWeight.Bold,
                                modifier = Modifier.background(androidx.compose.ui.graphics.Color(0xFFC8372D), RoundedCornerShape(10.dp)).padding(horizontal = 7.dp, vertical = 1.dp),
                            )
                        }
                    } else null,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp).then(
                        if (s.key == current) Modifier.border(1.dp, Tl.line3, RoundedCornerShape(50)) else Modifier,
                    ),
                    colors = NavigationDrawerItemDefaults.colors(
                        selectedContainerColor = Tl.raised, unselectedContainerColor = androidx.compose.ui.graphics.Color.Transparent,
                        selectedIconColor = Tl.heading, unselectedIconColor = Tl.muted,
                        selectedTextColor = Tl.text, unselectedTextColor = Tl.soft,
                    ),
                )
            }

            Text(
                "THEME", color = Tl.muted, fontSize = 12.sp, fontWeight = FontWeight.Bold, letterSpacing = 1.sp,
                modifier = Modifier.padding(start = 28.dp, top = 22.dp, bottom = 6.dp),
            )
            Box(Modifier.padding(horizontal = 12.dp)) { ThemePicker() }

            if (AppLock.enabled) {
                Row(
                    Modifier.padding(start = 24.dp, end = 24.dp, top = 18.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("App lock: on", color = Tl.soft, fontSize = 14.sp, modifier = Modifier.weight(1f))
                    OutlinedButton(onClick = { AppLock.lockNow() }) {
                        Icon(Icons.Filled.Lock, contentDescription = null, tint = Tl.soft, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Lock now", color = Tl.soft)
                    }
                }
            }

            Spacer(Modifier.height(20.dp))
            Box(Modifier.navigationBarsPadding().padding(bottom = 4.dp)) { MakerMark() }
        }
    }
}

/** The ☰ button that opens the menu. */
@Composable
fun MenuButton(open: () -> Unit) {
    androidx.compose.material3.IconButton(open) {
        Icon(Icons.Filled.Menu, contentDescription = "Open the menu", tint = Tl.soft)
    }
}
