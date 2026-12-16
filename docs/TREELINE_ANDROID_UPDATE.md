# Treeline Android update: version 0.27.0 (versionCode 42)

This brings the Android app up to date with builds 39 to 46: the build 43 UI audit, build 44's side menu and themed buttons, build 45's community alerts, and build 46's group chats with owners and admins. Use it with the source in `treeline-build46-source.zip`.

---

## 1. Set up the project (do this first)

1. Unzip `treeline-build46-source.zip`. If you already have an older Treeline project open, replace it with this copy rather than merging by hand.
2. Build the Rust engine and its Kotlin bindings. The mesh fixes from build 40 and the alerts and group changes from builds 45 and 46 live in this engine, so this step is required. Run it from the `treeline` folder:
   ```bash
   rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
   cargo install cargo-ndk
   export ANDROID_NDK_HOME=$HOME/Android/Sdk/ndk/<your NDK version>
   scripts/build-android-rust.sh
   ```
3. In Android Studio: **File › Open** and choose `treeline/apps/android`. Let Gradle sync.
4. Open Gemini and paste the prompt in section 2.

---

## 2. Prompt to paste into Gemini

> I'm working on Treeline, a peer-to-peer social app. The Kotlin/Compose UI in `app/src/main/java/social/treeline/app` talks to a Rust engine through UniFFI. The generated binding is `uniffi/treeline_ffi/treeline_ffi.kt`.
>
> The recent changes below were written without being compiled, because no Android SDK was available. Please:
>
> 1. Build the app (`assembleDebug`) and fix any compile errors or warnings-as-errors with the **smallest change possible**. Don't change behaviour, wording or layout.
> 2. Don't edit `uniffi/treeline_ffi/treeline_ffi.kt`; it's generated. If a call doesn't match it, fix the call site.
> 3. Don't add dependencies, Google Play services, Firebase, ML Kit, Crashlytics, analytics, ads or anything that contacts a server. The app must stay fully offline and peer-to-peer, and outside scanning services must not touch it.
> 4. Don't add anything that shows or logs a device's IP address.
> 5. When you're done, list every file you changed, with a one-line reason for each.
>
> The changed files, and what each change is meant to do:
>
> - **`ui/AppLock.kt`**
>   - The app lock uses BiometricPrompt. On API 30+ it allows only `BIOMETRIC_STRONG | DEVICE_CREDENTIAL`; on API 26–29 it allows `BIOMETRIC_WEAK | DEVICE_CREDENTIAL`.
>   - `LockCover` is a full-screen `androidx.compose.ui.window.Dialog` with `usePlatformDefaultWidth = false` and `decorFitsSystemWindows = false`, so it sits above any other dialog.
>   - Back calls `activity.moveTaskToBack(true)`.
>   - The "Hide in recent apps" switch only shows below API 33.
> - **`MainActivity.kt`**
>   - The activity extends `androidx.fragment.app.FragmentActivity` (needed by BiometricPrompt). `res/values/themes.xml` therefore uses `Theme.AppCompat.NoActionBar`.
>   - On API 33+, `setRecentsScreenshotEnabled(!lockOn)`.
>   - The Scaffold has a `topBar` showing `BrandHeader()`, hidden while a conversation is open (`tab == "messages" && thread != null`).
> - **`ui/Nature.kt`**: new `BrandHeader()`.
>   - Logo: `R.drawable.treeline_logo`.
>   - The word "Treeline" in Noto Serif SemiBold 25 sp. In Autumn and Northern Lights it's drawn with a gradient brush (`TextStyle(brush = …)`) and a soft glow `Shadow`; in Winter it uses `Tl.heading`.
>   - Under them, `TreelineStrip`, at 58 dp high.
>   - The header uses `statusBarsPadding()`, because the activity uses `enableEdgeToEdge()`.
> - **`ui/Home.kt`**: the old `TreelineStrip()` at the top of Home is removed; the header shows it on every tab now.
> - **`ui/Maker.kt`** (new): `RedEnsign()` draws a small Canadian Red Ensign on a Canvas. `MakerMark()` shows it with "Made in Canada by JGG" in small muted text.
> - **`ui/People.kt`**
>   - Adds `MyWalletPanel()`, `AppLockPanel()` and `MakerMark()` at the bottom.
>   - The pairing buttons are in a `FlowRow` (`@OptIn(ExperimentalLayoutApi::class)`).
> - **`ui/Jobs.kt`**
>   - New `MyWalletPanel()`: coin and address fields with Save and Clear, calling `setMyWallet(coin, address)` and `myWallet()`, plus a preview through `WalletBlock`.
>   - The flag dialog's buttons and the job card's tags are in a `FlowRow`.
>   - The job and scam warning text was made country-neutral.
> - **`ui/Messages.kt`**
>   - The conversation header has a wallet `IconButton` (`Icons.Filled.AccountBalanceWallet`). It asks first with an AlertDialog, then calls `sendWallet(to)`.
>   - Message bubbles show a wallet item as `WalletBlock`, with different wording for your own and the other person's.
>   - The name in the header has `weight(1f)` and an ellipsis.
> - **`ui/Market.kt`**
>   - `WalletBlock(w, title: String? = null, note: String? = null, copied: String? = null)` is now `internal` with optional labels.
>   - A deal card's bottom row is a `FlowRow` with "Receipt" and "Message {name}", the name shortened with an ellipsis.
>   - Several helpers changed from private to internal so Jobs.kt can use them.
> - **Resources**
>   - New adaptive launcher icon:
>     - `res/mipmap-anydpi-v26/ic_launcher.xml` and `ic_launcher_round.xml`;
>     - `res/drawable/ic_launcher_foreground.xml` and `ic_launcher_monochrome.xml`;
>     - `res/values/ic_launcher_background.xml` (color `#0F1311`).
>   - `AndroidManifest.xml` gained `android:roundIcon="@mipmap/ic_launcher_round"`.
>   - New vector logo `res/drawable/treeline_logo.xml`.
> - **`app/build.gradle.kts`**
>   - Adds `androidx.biometric:biometric:1.1.0`, `androidx.fragment:fragment-ktx:1.8.5` and `androidx.appcompat:appcompat:1.7.0`.
>   - versionCode 38, versionName "0.23.1".
>
> **Build 43 (UI audit) also changed:**
>
> - **`ui/Theme.kt`**: the colour scheme now starts from `lightColorScheme()` or `darkColorScheme()` and `.copy(...)`s **every** slot from the palette, including:
>   - `secondaryContainer`, which colours the NavigationBar indicator and selected chips;
>   - the `surfaceContainer*` slots, used by dialogs and menus;
>   - the tertiary slots and `outlineVariant`.
>   It uses `androidx.compose.ui.graphics.lerp` for two slightly raised surfaces.
> - **`MainActivity.kt`**
>   - The content Box uses `.padding(pad).consumeWindowInsets(pad).imePadding()`, so the keyboard is handled once for every screen. `ui/Messages.kt` no longer has its own `imePadding()`.
>   - The NavigationBar is hidden while a conversation is open.
>   - Market/Jobs is a `SingleChoiceSegmentedButtonRow` (`@OptIn(ExperimentalMaterial3Api::class)`).
> - **`ui/Nature.kt`**
>   - `BrandHeader` is 60 dp.
>   - New `Wordmark(size)`, shared with the lock cover.
> - **`ui/Home.kt`**
>   - The composer is a collapsed row until tapped, then the full panel, focused with a `FocusRequester`.
>   - The filter chips sit in a `FlowRow` with a "Met only" chip.
>   - New private `PostAction(...)`: icon + count. Comments use `Icons.Outlined.ChatBubbleOutline`, which needs material-icons-extended, already a dependency.
>   - `HomeScreen` has `@OptIn(ExperimentalLayoutApi::class)`.
> - **`ui/Market.kt`**
>   - The Sell button opens a `DropdownMenu`.
>   - The filters use `TlChip` in a `FlowRow`.
>   - `MarketNotice` is collapsible.
>   - The grid is `GridCells.Adaptive(150.dp)`.
>   - Dialog photos are sized from `LocalConfiguration.current.screenWidthDp`.
>   - A duplicated `@OptIn` on `DealCard` was removed.
> - **`ui/Jobs.kt`**: the filters use a `FlowRow`, and `JobsNotice` is collapsible.
> - **`ui/Voices.kt`**
>   - The emoji reactions are 44 dp circles in a `FlowRow`.
>   - The recording notice is a Column, with its button underneath.
>   - Comment names are ellipsized.
> - **`ui/Messages.kt`**
>   - Bubbles show a short time; tapping one toggles the full times.
>   - Bubbles have asymmetric chat corners.
>   - The message field has a rounded 24 dp shape.
> - **`ui/AppLock.kt`**: `LockCover` is fully opaque, with `ThemeBackdrop`, `TreelineStrip`, a card with the logo, `Wordmark(34.sp)`, a "SOCIAL" tag, a Locked pill, a full-width Unlock button and `MakerMark`.
> - **`ui/People.kt`**: a "SETTINGS" label above the wallet, app lock, theme and mesh panels.
>
> **Build 44 also changed:**
>
> - **`MainActivity.kt`**
>   - The bottom `NavigationBar` and the Market/Jobs segmented switch are gone.
>   - Instead, a `ModalNavigationDrawer` with `rememberDrawerState`. `gesturesEnabled = drawer.isOpen`, so an edge swipe doesn't fight the system back gesture. A `BackHandler` closes the drawer.
>   - The `when (tab)` has separate `"market"` and `"jobs"` cases.
> - **`ui/Drawer.kt`** (new)
>   - `Sections`: Home, Messages, Voices, Market, Jobs (`Icons.Filled.Work`) and People.
>   - `TreelineDrawer(current, pick)`: a `ModalDrawerSheet` 300 dp wide, `windowInsets = WindowInsets(0, 0, 0, 0)`. It has the brand header over `TreelineStrip`, a `NavigationDrawerItem` for each section, `ThemePicker()`, "Lock now" via `AppLock.lockNow()` and `MakerMark()`.
>   - `MenuButton`: the ☰ button.
> - **`ui/Nature.kt`**: `BrandHeader(modifier, onMenu)` shows the ☰ button when `onMenu` is given.
> - **`ui/Common.kt`**: new `actionBrush()` and `TlButton(onClick, modifier, enabled, contentPadding, content)`. It's a `Button` with transparent colours, drawn over the theme's gradient via `.clip(shape).background(brush, shape)`, with `alpha(0.45f)` when disabled. Every `Button` that used `containerColor = Tl.action` now calls `TlButton`.
> - **`ui/People.kt`**: the Theme panel and `MakerMark()` moved to the drawer.
>
> **Build 45 also changed:**
>
> - **`ui/Alerts.kt`** (new)
>   - `AlertState` object: the alert list, dismissed banners, `openRequested`, `loudCount`, `refresh()`.
>   - `AlertBanner(view)`: red banner for loud alerts, shown above every screen except Alerts.
>   - `AlertsScreen`: an "Not an official warning service" note, alert cards with Confirm / False / Mute, and Update / All clear on your own alerts.
>   - `SendAlertDialog`: kind chips, area, text, hours. The send runs `app.engine.sendAlert(kind.toUByte(), area, text, hours.toUInt(), updateOf, allClear)` inside `withContext(Dispatchers.IO)`, because it does several seconds of work.
>   - `AlertNotifier`: notification channel `"community_alerts"` at `IMPORTANCE_HIGH`, `VISIBILITY_PUBLIC`, with vibration. `show()` posts a notification whose intent carries the extra `"open" = "alerts"`.
> - **`TreelineApp.kt`**: in `pollEvents`, an `alert` event with `new` and `loud` true calls `AlertNotifier.show`. `group_invite` events are described.
> - **`MainActivity.kt`**
>   - `onCreate` and `onNewIntent` read the `"open"` extra; `AlertNotifier.ensureChannel` runs at start.
>   - The content is a Column: `AlertBanner` (unless the tab is alerts), then a `Box(Modifier.weight(1f))` holding the `when (tab)`, which has a new `"alerts"` case.
> - **`ui/Drawer.kt`**: new section "alerts" (`Icons.Filled.Warning`) with a red count badge.
> - **`ui/Messages.kt`**
>   - Group invites show as cards with Join (`TlButton`) and Decline, calling `acceptGroupInvite(id)` and `declineGroupInvite(id)`.
>   - `NewGroupDialog(people, close, opened)` opens the new group after it's made; only trusted people can be picked.
> - **New engine functions** (in the regenerated binding): `alerts(withMuted)`, `alertKinds()`, `sendAlert(...)`, `voteAlert(id, says)`, `muteAlertsFrom(author, on)`, `groupInvites()`, `acceptGroupInvite(id)`, `declineGroupInvite(id)`.
> - **`app/build.gradle.kts`**: versionCode 41, versionName "0.26.0".
> - **Notifications:** on Android 13+ the app needs `POST_NOTIFICATIONS`. It is declared in the manifest; make sure the app asks for it at runtime (once is enough) if it does not already. Don't add any push service; notifications are local only.
>
> **Build 46 also changed:**
>
> - **`ui/GroupInfo.kt`** (new)
>   - `rememberGroupInfo(id)` loads `groupInfo(id)` (JSON) again on every change.
>   - `groupSubtitle(g)` gives the "3 members · you own it" text.
>   - `SystemLine(m)`: a centred line for items with `"system": true`.
>   - `GroupLockedBar(info, onDelete)` replaces the message box when you can't send.
>   - `groupManage(id, action, args)` is a suspend helper around `app.engine.groupManage`.
>   - `GroupInfoDialog(id, close, openDm, deleted)`: a `Dialog` with `usePlatformDefaultWidth = false` and a scrolling Column. It holds the name and description, the "Only admins can send messages" `Switch`, `MemberRow`s with role tags and actions in a `FlowRow`, and Add people, Leave, Close and Delete. Every risky action asks first with an `AlertDialog`.
>   - It also has `EditGroupDialog` and `AddPeopleDialog`, and needs `@OptIn(ExperimentalLayoutApi::class)` for `FlowRow`.
> - **`ui/Messages.kt`**
>   - `ThreadView` has a new parameter, `openOther: (Thread) -> Unit`, so "Message" in the member list can open a DM.
>   - For groups, the header shows the members and opens `GroupInfoDialog` (tapping the title or an `Icons.Filled.Info` button).
>   - The message list uses `itemsIndexed`. System lines show as `SystemLine`. Other members' messages go through `Bubble` → `BubbleBody`, with a 30 dp `Avatar` and the name only at the start of a run.
>   - When you can't send, `GroupLockedBar` replaces the composer, using `return@Column`.
>   - The group list hides a group that has a pending invite (a re-invite), sorts by `last_at`, and uses `groupSubtitle`.
> - **New engine functions** (in the regenerated binding): `groupInfo(id)` and `groupManage(id, action, args: List<String>)`. Actions:
>   - `add` [ids…], `remove` [id], `admin` [id, "on"|"off"], `owner` [id];
>   - `edit` [name, description], `only_admins` ["on"|"off"];
>   - `close`, `leave`, `delete`.
> - **`app/build.gradle.kts`**: versionCode 42, versionName "0.27.0".
>
> The places most likely to need a small fix:
> - BiometricPrompt and FragmentActivity imports.
> - The `Dialog`/`DialogProperties` parameters in `LockCover`.
> - The `FlowRow` opt-ins.
> - `TextStyle(brush = …)` together with `shadow` in `BrandHeader`.
> - The `internal` visibility of helpers shared between Market.kt and Jobs.kt.
> - `ColorScheme.copy(...)` slot names.
> - The `SegmentedButton` and `SegmentedButtonDefaults.colors(...)` parameter names.
> - `consumeWindowInsets(PaddingValues)` (may want `@OptIn(ExperimentalLayoutApi::class)`).
> - The `ModalDrawerSheet` and `NavigationDrawerItemDefaults.colors(...)` parameter names.
> - The `BackHandler` import (`androidx.activity.compose.BackHandler`).
> - `NotificationChannel` / `NotificationCompat` imports and the `PendingIntent` flags (`FLAG_IMMUTABLE`) in `AlertNotifier`.
> - The `UByte`/`UInt` conversions in the `sendAlert` call.
> - `return@Column` inside `ThreadView`, the `::act` local-function reference in `GroupInfoDialog`, and `Modifier.weight(1f, fill = false)` in `MemberRow`.

---

## 3. What's new on Android (builds 39–46)

**Build 46: group chats with owners and admins**
- Every member can now read every other member, not just the person who made the group.
- Tap the group's name for Group info:
  - members with Owner and Admin tags;
  - Make admin, Make owner, Remove;
  - Add people, the "Only admins can send messages" switch;
  - Leave, Close group.
- Changes show as lines in the chat. Other members' messages show their picture and name.

**Build 45: community alerts and group chat fixes**
- **Alerts** in the side menu: fire, flood, power out, road closed, shelter, missing person, other danger. Loud alerts get a red banner and a lock-screen notification.
- Alerts from people you trust travel 20 hops; strangers' travel 7, quietly, until two trusted people confirm them.
- Text only, no links or phone numbers, 2 per person a day, a few seconds of work to send, gone within 24 hours. An all-clear replaces the alert everywhere.
- **Group chat works:** invites from someone you haven't paired back show with Join and Decline, and members whose keys arrive late still get the group key.


**Build 39: lock, wallets, layout, wording, maker mark**
- **App lock:**
  - On Android 11+, only strong biometrics or the phone's PIN, pattern or password unlock it.
  - The lock sits above every open dialog, and Back can't get past it.
  - On Android 13+ the app switcher shows a blank card while the lock is on.
- **Your wallet, for getting paid:**
  - People › "Your wallet": a coin and address kept on this phone only.
  - In a conversation, the wallet button sends it to the other person, who sees the address and a QR code.
  - Job posts never carry a wallet.
- **Narrow phones (360 dp):** rows that could run off the screen now wrap onto a second line: deal buttons, flag buttons, pairing buttons and job tags. Long names are shortened.
- **Wording:** the job and scam warnings don't name one country.
- **Maker mark:** "Made in Canada by JGG" with a small Red Ensign (now at the bottom of the side menu).

**Build 40: mesh overload protection (in the Rust engine, so no Kotlin changes)**
- Chat keys are passed on only the first time a device sees them. This fixes a flood that could swamp a crowd.
- When two devices meet, they compare summaries and send only what's missing. In a 30-device test, re-meeting traffic fell from 78 MB to about 350 KB.
- Limits per nearby device:
  - packet rate;
  - a device that sends forged posts is ignored for 15 minutes;
  - photo and video requests are capped.
- Older versions still sync with this one.

**Build 44: side menu, Jobs on its own, themed buttons**
- The bottom tab bar is replaced by a menu down the left side, opened with ☰, like the desktop sidebar. It holds the six places, the theme picker, Lock now and the maker mark.
- Jobs is its own place, separate from Market.
- Main buttons match the desktop: a gradient in Autumn and Northern Lights, maple red in Winter.

**Build 43: UI audit**
- No more stray purple: every colour comes from the Treeline theme.
- A slimmer header. Home's composer opens when tapped. Market and Jobs have one row of filters and short notices.
- The keyboard never hides what you type or leaves a gap. Open conversations are full-screen.
- Two-column Market on every phone. Rows that were cut off now wrap. Posts get compact action icons. Chat bubbles show short times.
- The lock cover is fully opaque and carries the Treeline branding.

**Build 41: header and launcher icon**
- The logo, the "Treeline" wordmark in the theme's colours and the forest strip are at the top of every tab, as on desktop.
- There's a proper adaptive launcher icon, including the themed icon on Android 13+.

---

## 4. Check on a real phone

- [ ] **Groups with three phones:** A pairs with B and C, but B and C don't pair with each other. A makes a group. B and C each send a message: everyone sees all three people's messages.
- [ ] Tap the group's name: Group info shows everyone, with A as Owner. A taps Make admin on B: every phone shows the line "… made … an admin".
- [ ] B (admin) renames the group and turns on "Only admins can send messages". C's message box is replaced by "Only admins can send messages in this group."
- [ ] C leaves: A and B see "C left". C still sees the old messages and can delete the conversation.
- [ ] Remove, Leave and Close all ask first.
- [ ] **Group chat:** on phone A, pair with B; B doesn't pair back. A makes a group with B and sends a message. B sees the invite under Groups with Join/Decline; after Join, the message is there and both can reply.
- [ ] **Alerts:** open Alerts from the menu and send a test "Other danger" alert. It takes some seconds with a progress state, and the app stays usable.
- [ ] On a paired phone, the alert shows as a red banner and a notification that vibrates and shows on the lock screen. Tapping the notification opens Alerts.
- [ ] An alert with a link or phone number is refused with a clear message.
- [ ] Send an all-clear: the banner goes away on the other phone.
- [ ] The launcher shows the Treeline icon: two green trees and a red sun on dark. With themed icons on (Android 13+), it takes your wallpaper colours.
- [ ] Every tab has the slim header (logo, wordmark, trees), below the status bar and not under it. Switch through Autumn, Winter and Northern Lights.
- [ ] Nothing is purple anywhere: menu, dialogs, chips, switches.
- [ ] ☰ opens the side menu, with Home, Messages, Voices, Market, Jobs and People. Tapping one goes there and closes the menu. Back and swiping left close it.
- [ ] Market and Jobs are separate places.
- [ ] Main buttons (Sell, Post, Send, Unlock…) show the theme's gradient: maple to amber in Autumn, aurora in Northern Lights, solid red in Winter. Disabled ones look faded.
- [ ] Opening a conversation hides the header. The message box sits right on top of the keyboard, with no gap.
- [ ] Home: the composer opens when tapped, the keyboard comes up, and posting closes it. The actions under a post fit on one line on a normal phone.
- [ ] Market shows two columns, and the Sell menu offers both options.
- [ ] Voices: all six reactions show.
- [ ] App lock:
  - turn it on in People;
  - leave the app and come back: it asks for your fingerprint or PIN;
  - Back from the lock goes to the home screen;
  - nothing of the app shows through the lock screen;
  - the app switcher shows a blank card (Android 13+).
- [ ] Wallet:
  - save a coin and address in People;
  - send it from a conversation;
  - the other phone shows the address and a QR code.
- [ ] On a small phone, or with display size set to Large, no buttons are cut off on deals, flags, pairing or job cards.
- [ ] "Made in Canada by JGG" with the flag shows at the bottom of the side menu.
- [ ] Two phones on the same Wi-Fi find each other, and a post made on one shows on the other.

If the launcher still shows an old icon after updating, restart the phone or remove the app from the home screen and add it back.
