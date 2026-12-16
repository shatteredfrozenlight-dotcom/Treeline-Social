# Treeline-Social

Offline social media: think offline, encrypted X, but with a way better design.

# Treeline

A peer-to-peer social network that travels phone to phone. No servers, no accounts, no algorithm, no bots.

- **Posts:** short stories (up to 600 characters) with photos or files, long-form articles, and voice posts
- **Feed:** strictly newest first. Nothing is ranked, boosted or hidden.
- **Transport:** Bluetooth LE mesh for text, Wi-Fi Direct for media. No internet needed.
- **Privacy:** end-to-end encrypted DMs (Noise XX, the same pattern bitchat uses), and posts that melt after a set lifetime
- **Authenticity:** a web of trust built from in-person vouching, proof-of-work and rate limits. AI keys are flagged and only allowed in group chats that invite them.
- **Platforms:** Android (Kotlin), Linux and Windows (Tauri), all sharing one Rust core

## Build 1: the protocol core

This build is `crates/treeline-core`, the shared Rust library. It has no radio or UI code yet. It defines what goes over the air and the rules every client applies.

| Module | What it does |
|---|---|
| `identity` | Ed25519 signing key + X25519 DH key, bound together with a human/machine flag. Fingerprints and 6 spoken check-words. |
| `post` | Signed stories, articles and voice posts. Media is referenced by hash and sent separately. |
| `pow` | Proof-of-work on every post (18 bits by default). |
| `vouch`, `trust` | In-person vouches and the local web of trust: 2 vouches from trusted people make you trusted, up to 3 steps out. Flag 2 of someone's vouchees as bots and that person's vouches stop counting. |
| `ratelimit`, `policy` | The anti-bot relay rules (see below). |
| `store` | A deduplicated, self-expiring, chronological post store. |
| `dm` | Encrypted DMs over Noise XX. Each side's identity is sent inside the handshake, messages can arrive out of order, and replays are rejected. Machine keys are refused. |
| `wire` | The versioned, compact packet format (postcard encoding). |
| `node` | Everything combined into the one object the Android and desktop apps will drive. |

### The rules every phone enforces

The public timeline is open to everyone: you don't need to pair with or be vouched for by anyone to post, to be seen, or to see. These rules keep it from being flooded.

1. A post must verify: valid signature, a human key, content limits and enough proof-of-work.
2. Expired posts, and posts timestamped in the future, are dropped.
3. Keys you flagged are dropped, along with all their posts.
4. Each author may post 7 times, then waits 3 minutes before the count starts again; every phone applies this to everyone, and your own app shows the countdown. Someone who posts less often than every 3 minutes never meets it. Reposts and quotes count as posts. Authors nobody has vouched for also share one large safety cap (a burst of 120, then 600 an hour), because new keys cost nothing to make. A normal town never comes near it; it only stops a swarm of throwaway keys.
5. Every post shows on the timeline and travels up to 7 hops, vouched or not. Vouching adds a ✓ "met in person" badge and an "Only people I've met" filter, nothing more.
6. Vouches are only relayed when they come from people you trust, so a bot ring can't spread its own fake vouches. Vouches from strangers are kept aside (at most 2,000) in case the voucher becomes trusted later.
7. Posts from people nobody has vouched for can fill at most half of a phone's storage and are removed first when it's full. A swarm of throwaway keys can never push out posts from people you trust.
8. Packets over 96 KB, or with trailing bytes, are refused.
9. A post can carry the name its author chose. It's signed but not proof of anything, so apps show it next to the author's short id ("Maple ~83d29f8f") unless you've named them yourself. Names can't contain direction-reversing or invisible characters.
10. Anyone can be hidden on your own device (Hide on a post; undo on People). Their posts are deleted there and not passed along.

## Build 2a: Shield, Treeline's own file safety checker

`crates/treeline-shield` checks every photo, voice clip and file on the sender's phone before it's sent, and checks it again on the receiver's phone before it's shown. The second check is there because a modified app could skip the first.

Shield is completely self-contained:
- No operating-system antivirus: no Microsoft Defender/AMSI and no Google Play Protect.
- No ClamAV and no cloud lookups.
- It's pure Rust with no native code, and every library it uses has a permissive licence (MIT or Apache).
- Nothing about your files leaves the device.

| Step | What happens |
|---|---|
| 1. Size | Anything over 25 MB is refused (1 MB for text). |
| 2. Real type | The type is detected from the bytes, never the name. Programs (Windows, Linux, Android, macOS), scripts, installers, shortcuts, archives, disk images, Office files, web pages, SVG, and anything unrecognised are refused. |
| 3. Name tricks | Refused: hidden right-to-left characters (`photo‮gpj.exe`), double extensions (`invoice.pdf.exe`), names that don't match the contents, and 120+ dangerous extensions. |
| 4. Signatures | Treeline's own rules look for hidden programs, archives appended to the end of a file, PHP web shells, hidden scripts and known-bad files. Rule updates are signed, must be newer than the rules in use, and travel over the mesh. |
| 5. Rebuild | **Photos** are re-drawn from pixels, which removes GPS location, camera serial numbers and any hidden payload. Orientation is kept, and photos are scaled to 2560 px. **Voice clips**: the Ogg container is fully checked and re-packaged with its tags removed; the audio isn't re-encoded, so quality is identical. **Text**: hidden text-direction characters are removed. **PDFs** are inspected, including compressed object streams, and refused if they contain JavaScript, launch actions, embedded files, XFA forms, form submission, JBIG2 images or encryption. Disguised names like `/J#61vaScript` are caught, and so are zip bombs. |
| 6. Re-check | The rebuilt file is scanned again. |

The sender sees a plain explanation when something is blocked, for example: *"This is a Windows program (EXE/DLL). Treeline doesn't send programs, scripts, archives or documents that can run code."*

Try it on your own files (cleaned copies are saved next to the originals, and nothing leaves your computer):

```bash
cargo run --release -p treeline-shield --example check -- photo.jpg clip.opus notes.txt
```

## Build 2b: background sending and receiving over any connection

`crates/treeline-net` lets Treeline find nearby devices, send and receive in the background, over **WLAN, Wi-Fi Direct and Bluetooth**, using whichever is available.

- **One neighbour, many links:** if someone is reachable over several connections, Treeline sees one neighbour and uses the best link: WLAN, then Wi-Fi Direct, then Bluetooth. If that link drops (Wi-Fi turned off, out of range), it moves to the next without interruption.
- **Store-and-forward:** when someone comes into range, Treeline hands them the posts and vouches they're missing. Posts travel with people as they move around town.
- **Media waits for a fast link:** text goes over anything. Photos, voice clips and files go over WLAN or Wi-Fi Direct only, in 32 KB chunks. Every piece is checked against what the author signed, and the whole file goes through Shield before it's kept. Media from public posts is fetched for everyone's posts, at most 32 files waiting at once.
- **Real WLAN transport:**
  - Finds neighbours with local-only multicast beacons, which never leave the network and carry a random number, not your identity.
  - Talks over TCP.
  - Keeps a permanent connection to any **relay** you give it (`--peer host:port`). That's how it joins an extended mesh network.
- **Bluetooth support:** frames are split for Bluetooth's small packets and reassembled with strict limits.
- **Timestamps everywhere:**
  - Posts show **Sent** (the author's time, signed) and **Received** (this device's time).
  - DMs have encrypted **delivery receipts** ("Sent 8:02 AM · Delivered 8:03 AM").

Bluetooth and Wi-Fi Direct need each platform's radio APIs, so they arrive with the Android and desktop apps. See `docs/BACKGROUND.md` for how each platform keeps Treeline running in the background.

**Try it on two computers on the same Wi-Fi:**

```bash
cargo run --release -p treeline-net --example node        # on both computers
# type a line + Enter to post; it appears on the other with sent/received times
cargo run --release -p treeline-net --example node -- --port 47700              # act as a relay
cargo run --release -p treeline-net --example node -- --peer 192.168.1.20:47700 # join that relay
```

## Build 3: private DMs and group chats

`crates/treeline-chat` makes DMs and group chats readable only by the people in them. Phones that carry the messages can't see what they say, who sent them, who they're for, or even roughly how long they are. See `docs/PRIVACY.md` for the full picture.

- **DMs:** Olm (Double Ratchet) from vodozemac 0.10, Matrix's audited Rust library. They work offline: the message waits on the mesh for up to 7 days until it reaches the recipient, who then sends back an encrypted "delivered" receipt.
- **Group chats:** Megolm sender keys, shared only with members.
  - The admin signs the member list. Removing someone changes every key, so they can't read what follows.
  - Sender keys rotate every 100 messages or 7 days.
  - Messages that arrive before their key are held until it does.
- **Sealed envelopes:** HPKE (RFC 9180) for DMs, a per-epoch group key for groups. Everything is padded to standard sizes, so DM and group envelopes look identical.
- **AI members:** allowed only in groups that opt in, always labelled, and never in DMs.
- **Invites:** only from people you've added as contacts.

The test node does encrypted DMs too: run it on two computers, use `/people` to see who's in range, then `/dm <id> message`.

## Build 4: Spaces (live audio rooms)

`crates/treeline-spaces`, plus its mesh support in `treeline-net`, adds public live audio rooms for the people nearby. See `docs/SPACES.md`.

- **Finding Spaces:** announcements travel over any link. The audio travels over Wi-Fi Direct or WLAN, with listeners re-sharing it up to 3 hops from the host. If a listener's relay walks away, it finds another way in.
- **Who speaks:** the host approves raised hands by default. Optional auto-approve covers vouched people only unless the host opens it up. Up to 6 people on stage.
- **Signed audio:** speakers sign every audio packet, and each device plays only speakers the host approved. AI keys can never speak.
- **Recording is the host's option.** It shows a banner on every device and needs each speaker's OK. (Until build 23 nothing was actually saved; see Build 23.)
- **Smooth playback:** a jitter buffer reorders packets and marks lost ones so the decoder can conceal them.

The test node runs Spaces too: `/space <title>`, `/spaces`, `/join 0`, `/hand`, `/requests`, `/approve <id>`, `/auto on`, `/record on`, `/ok`, `/end`. Voice itself needs the apps' microphone and speaker.

## Build 5: the desktop app (Linux and Windows)

`apps/desktop` is a Tauri 2 app on top of the same Rust crates. It has four screens: Home (stories, articles, voice posts, attachments), Messages (DMs and groups), Voices (Spaces) and People (pairing). It keeps running the mesh while the window is open, and it ticks every 25 ms.

What works on desktop:
- **Finding people:** nearby computers are found over WLAN with no setup. To reach a bigger mesh, type a relay address into the Relay box.
- **Posting:** posts carry Sent and Received times. Anything you attach goes through Shield first, and rejected files never leave your computer.
- **Pairing:** each side copies a pairing code (or scans the QR) and checks that the six words match. Pairing makes you contacts and vouches for each other. Pairings are saved and come back after a restart.
- **Messages:** encrypted DMs with Sent and Delivered ✓✓ ticks, and encrypted group chats.
- **Voices:** real microphone and speakers. Start a Space, join one, raise a hand, approve speakers, and move someone back to the audience. One person speaks at a time; the others raise a hand to go next. There are auto-approve and vouched-only switches. Recording shows a banner that each speaker has to accept, and there are reactions and End.
- **Voice posts:** record a voice note in the app (up to 3 minutes), play it back, and post it. Shield checks it like any file. Voice clips play through the app's own player.
- **Network access:** the app never reaches the internet. Fonts come from the system, and the window's content security policy blocks every outside address.

### Build it yourself

Linux (Ubuntu 22.04 or newer):
```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libasound2-dev cmake
cd apps/desktop && npm ci && npx tauri build
# -> target/release/bundle/deb/Treeline_0.7.2_amd64.deb and appimage/Treeline_0.7.2_amd64.AppImage
```

Windows 10 or 11: install Rust from rustup.rs (choose the MSVC option, which brings Visual Studio Build Tools), Node.js 20 and CMake (for the Opus voice codec), then:
```powershell
cd apps\desktop; npm ci; npx tauri build
# -> target\release\bundle\nsis\Treeline_0.7.2_x64-setup.exe  (installs for the current user only, no admin needed)
```
WebView2 is already part of Windows 10 and 11.

Using GitHub: put the folder in a private repo and open **Actions**, then **Desktop builds**, then **Run workflow** (`.github/workflows/desktop.yml`). It runs every test and then builds the Linux packages and the Windows installer on GitHub's own machines. The finished files appear as downloads on the run page.

### Desktop limits in this build
- **No echo cancellation yet.** Use headphones when speaking in a Space with your speakers on, or others may hear themselves back.
- **Not everything is saved yet.** Your identity, name, pet names, relays and pairings are saved. Posts, chat history and chat sessions are kept only while the app is open. Storage is the next build.
- **Where keys are kept:** keys sit in a private file in your app data folder (owner-only on Linux, per-user on Windows). They don't use the system keyring or TPM yet.
- **Screenshots:** the screenshot flag is for the phone app. Desktop systems don't tell apps when a screenshot is taken.

## Build 6: open timeline, voice notes, one voice at a time

- **The public timeline is open.** Anyone's posts show up and travel the whole mesh, with no pairing needed. Pairing is still how you start private messages and how the ✓ "met in person" badge works. Photos and voice clips from everyone's posts are fetched too. Bot protection now rests on proof-of-work, per-person rate limits, a large shared cap for brand-new keys, and Hide.
- **Display names on posts:** the author's chosen name travels with the post, marked with their short id.
- **Voice notes:** the Voice post tab records from your microphone (up to 3 minutes) with a level meter, lets you play it back before posting, and checks it with Shield. Clips in the feed play through the app's own player (`crates/treeline-audio`: cpal for the devices, libopus for the codec), which keeps playing through feed refreshes.
- **One voice at a time in Spaces:**
  - **Taking the floor:** a speaker on stage taps **Open mic**. If nobody is talking, the floor is theirs and the mic goes live.
  - **Waiting a turn:** while someone else is talking, the button reads **Raise hand to go next**, and you join the "Up next" line. When the speaker taps **Close mic**, the floor passes to the first person in line and their mic opens by itself.
  - **No talking over people:** the host signs who has the floor into the room state. Every phone and computer plays only that person and refuses everyone else's audio, including the host's own and audio from a modified app.
  - **Moderation:** the host can **Close their mic** or take someone out of the line.
  - **Dropped speakers:** if the floor holder goes silent for 15 seconds (they left, or didn't take their turn), the floor passes on.

## Build 7: quotes, reposts, and 7 posts then a break

- **Repost** passes a public post on unchanged. **Quote** adds your words on top. Either way the original travels inside, still signed by its author, so it can't be edited along the way, and it reaches people who never got it directly.
  - **Reposting a repost** passes on the original.
  - **Nesting:** a post can carry a quote that carries one more post, and no deeper. The wire format itself enforces this.
  - **Melting:** a repost or quote melts no later than the original, so nobody can keep your post alive past the lifetime you chose.
  - **Hidden people:** reposts of someone you've hidden don't show, and quotes of them show "From someone you've hidden."
  - **Counts:** posts show how many reposts and quotes this device has seen, and whether you've reposted.
- **Post limit:** 7 posts, then a 3-minute cooldown, then a fresh 7. The composer shows "4 of 7 left", and then "next in 2:41" until you can post again.

## Build 8: the Android app (first version)

`apps/android` is a Kotlin and Jetpack Compose app. It has the same four screens as the desktop app (Home, Messages, Voices, People) in the same dark green and maple red. Under it is the same engine:
- **One shared session.** `crates/treeline-app` holds the session, profile storage, pairing codes and name rules. The desktop app now uses it too, so a phone and a computer pair with the same codes and behave the same way.
- **The bridge.** `crates/treeline-ffi` exposes that session to Kotlin through UniFFI.
- **Sound.** Voice notes and Spaces go through the phone's AudioRecord and AudioTrack (with echo cancellation from the phone's voice mode) and the same Opus code as desktop.

What's in it:
- **Home:**
  - Stories, articles and voice posts.
  - Photos from the photo picker, checked by Shield on the phone (location and camera data removed). They show under the text.
  - Voice notes recorded in the app, with a level meter and playback before you post.
  - Repost and Quote, the "7 of 7 left" count and the cooldown timer, Hide, and the "Only people I've met" filter.
- **Messages:** encrypted DMs with Sent and Delivered ✓✓ times, and encrypted groups. Screenshots and screen recording are blocked on the Messages tab (Android's FLAG_SECURE).
- **Voices:** start, find and join Spaces. Open mic, raise a hand to go next, close mic, the host's approvals and switches, the recording banner and consent, and reactions.
- **People:** your QR code and check-words, scanning a friend's QR with the camera, sharing or pasting codes, people you know, hidden people, and relays.
- **In the background:** a quiet foreground notification keeps the mesh running, with the Wi-Fi multicast lock held so phones can find each other.
- **Privacy:** cloud backup and device transfer are turned off, so keys never leave the phone that way.

### Build the APK

On GitHub: **Actions**, then **Android build**, then **Run workflow** (`.github/workflows/android.yml`). The finished APK downloads from the run page; on the phone, allow installs from your browser or file manager and open it.

On your own computer (Android Studio with the NDK installed):
```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk
export ANDROID_NDK_HOME=$HOME/Android/Sdk/ndk/<version>
scripts/build-android-rust.sh      # engine for phones + Kotlin bindings
# then open apps/android in Android Studio and press Run
```

The release APK is signed with Android's debug key, so it installs directly. Make your own signing key before handing it to many people, because later updates have to be signed with the same key.

### Android limits in this first version
- **Speaking in a Space works while the app is open.** Listening and the mesh keep running in the background.
- **Screenshots in Messages are blocked rather than reported** to the other person.
- **Posts and chat history aren't saved yet** (same as desktop). Your identity, name, pairings, hidden people and relays are saved.
- **Not yet built or run on a phone.** This workspace can't reach Google's Android downloads, so the APK is built by the GitHub workflow. The phone engine itself is tested here: two phones in one test find each other over Wi-Fi, post, pair, message, send a voice note, and talk in a Space with real audio taking turns (`crates/treeline-ffi/tests/phones.rs`).

## Build 9: video (720p max, 5 minutes max)

Video is sized for a peer-to-peer network, so nobody waits hours for a download.

- **Under 5 minutes, or it's refused.** Longer videos get a clear message before anything is sent.
- **720p at most.** Bigger videos (1080p, 4K) are shrunk to fit 1280×720. Videos at 480p or smaller are kept at their size, never blown up. At most 30 frames a second.
- **Rebuilt on the sender's device.** Treeline decodes the video and encodes it again as plain H.264 (about 1.5 Mbit/s at 720p), with the sound rebuilt as Opus. A 5-minute video comes out at about 55 MB; a 1-minute 1080p phone clip went from 76 MB to 12 MB.
- **Hidden data is stripped.** The rebuild only copies pictures and sound, so location, camera tags and anything else in the original file are dropped. Shield checks the result on the way out and again on every receiving device, and refuses anything that isn't the plain format Treeline makes.
- **Shown under the text.** A video in a post appears below the words with a play button, like photos.
- All of this is Treeline's own code (OpenH264 for the picture, Opus for sound). No outside scanner or online service touches the video.

### Video limits in this build
- **HEVC (H.265) videos can't be read yet.** Newer iPhones and some Android phones record in HEVC by default; you get a message asking you to switch the camera to "Most compatible" / H.264. Support is planned.
- **Preparing takes time.** It runs in the background with a progress bar and a cancel button. On a desktop, a 1-minute video takes about 35 seconds; phones will be slower.
- **Linux playback needs GStreamer plugins** (the .deb installs them).
- **Android video hasn't been run on a real phone yet.** The phone engine's video path is tested here.

## Build 46 (desktop 0.27.0, Android 0.27.0): group chats that work like group chats

### Why groups felt like two-way chats

A group's messages could only travel between the person who made it and each member, never between the members themselves. Each member's phone needs every other member's chat keys to hand them its own group key. The person who made the group had everyone's keys, but members who had never paired with each other didn't. So Juniper's messages reached Rowan, who made the group, but never Alder. **Fixed:** whoever makes a change now hands every member the other members' chat keys along with it, so everyone in a group can read everyone else from the first message.

### Owners and admins

- **The owner** is whoever made the group (or was handed it). The owner can do everything:
  - make members admins, or take that back;
  - hand the group to someone else, and stay on as an admin;
  - close the group for good.
- **Admins** can:
  - add people they've paired with;
  - remove members (not the owner or other admins);
  - rename the group and give it a description;
  - set "Only admins can send messages", for announcement groups.
- **Everyone** can leave. If the owner leaves, the group goes to an admin first, or else to the next person.
- **Every device checks every change.** A change is signed by whoever made it, and each device checks that person was allowed to make it before taking it. A member can't rename the group or take it over, even with a modified app.
- **People who are removed are told**, and get no new keys, so they can't read anything sent after.

### In the conversation

- **Group info**: tap the group's name, or the info button. It shows:
  - the name and description;
  - every member, with Owner and Admin tags;
  - Message, Make admin, Make owner and Remove buttons, depending on your role;
  - Add people, Leave and Close.
- **Every change shows as a line in the chat**, for example "Sam made Dana an admin", "Lee left" or "Sam set the group so only admins can send messages".
- **Other members' messages** show their picture and name, once per run of messages.
- **If you can't send**, the message box is replaced by the reason: only admins can send, the group was closed, or you're no longer in it.
- **Leaving keeps the conversation.** You can read what's there until you delete it. If you're invited back, the same conversation carries on.
- **Confirmations happen inside the app**, for remove, leave, close, hand over and delete. The system's own pop-up didn't show on some Linux desktops.

### Compatibility

- Chat saves from build 45 and earlier open and are upgraded: the old admin becomes the owner. Tested with real build 45 saves on two desktops.
- **Everyone in a group needs build 46.** Older versions can't read the new group format.

### Tested

- 25 private-chat tests, 6 of them new:
  - an admin can't overrule the owner;
  - a forged change is refused;
  - only admins can post in an announcement group;
  - leaving, and handing the group on;
  - roles survive a restart;
  - a removed member's old keys are ignored.
- A save-upgrade test, and an 8th phone test where an admin renames the group, switches on "only admins can send", and a member leaves.
- On two desktops:
  - make admin;
  - change the description;
  - an admin's message arrives;
  - leave, then be added back into the same conversation;
  - announcement mode locks the message box;
  - remove, with the in-app confirmation.

### Not yet tested
- The Android group info screen, system lines and locked message box are only syntax-checked. They need a build in Android Studio (see `TREELINE_ANDROID_UPDATE.md`).

## Build 45 (desktop 0.26.0, Android 0.26.0): community alerts, and group chat that works

### Group chat fixes

Two bugs meant a group could look created but never carry a message:

- **Invites from someone you hadn't paired back were thrown away.** If Sam paired with you in person but you hadn't paired back yet, Sam's group invite was silently ignored. Now it waits under Messages › Groups as "Sam added you · 3 members · not paired back yet" with **Join** and **Decline**. Nothing from the group shows until you tap Join. Declined groups stay declined. At most 50 invites wait at once.
- **The group key could be skipped.** If the creator didn't yet have a member's chat keys, that member never got the group key and couldn't read anything. Treeline now remembers the keys it owes and sends them as soon as that person's chat keys arrive.
- When you create a group, it opens straight away. Only people you trust can be picked as members.

Tested: three phones chatting in a group, an invite from someone not paired back, and a member whose keys arrive late. On two desktops, the invite showed, Join opened the group, and the message sent before joining was there.

### Community alerts

A new **Alerts** place for real emergencies: fire, flood, power out, road closed, shelter / help, missing person, or other danger. An alert is shown as an emergency:
- a red banner across the top of every screen until you dismiss it;
- on Android, a high-priority notification (vibrates, shows on the lock screen) in its own "Community alerts" channel, which you can silence in Android settings;
- it travels ahead of everything else when two devices meet.

**Reach depends on trust.** An alert from someone you've met in person, or someone vouched for by your trusted contacts, gets loud treatment and travels up to **20 hops**. An alert from a stranger travels at most **7 hops**, shows as UNVERIFIED and makes no banner or notification, until two people you trust confirm it. Two "this is false" votes from trusted people take it back down.

**What keeps it from being used for spam, porn or junk:**
- **Text only.** No photos, video, files or voice. At most 280 characters, plus a 60-character area name.
- **No links or contact details.** Links, "@" handles, web addresses (even spelled out like "dot com"), phone numbers (7+ digits in a row), wallet-style long strings, hidden or look-alike characters and long blank space are all refused on the sender's device and dropped by every device that sees them.
- **Costly to send.** Each alert needs a small proof of work: about 3 to 10 seconds on a laptop, longer on a phone. Fine for a real emergency, expensive for a spammer.
- **Two alerts a day per person**, each with up to 12 updates. Every alert expires within 24 hours.
- **Strangers are capped.** Each device holds at most 20 alerts from people it doesn't trust. A test with 1,000 fake accounts flooding the mesh made nothing loud anywhere.
- **Anyone can mute a person's alerts**, and votes are signed, so one person can't vote twice.

**Updates and all-clear.** The sender can update an alert or send an **all-clear**, which replaces it everywhere it went.

**Not an official warning service.** The Alerts screen, the send form and the licence (§18) all say so: follow emergency services and call your local emergency number. "From someone you trust" doesn't mean the alert is accurate.

### Smaller changes
- A flag reason read "Asks for banking, SIN, ID or passwords". "SIN" is Canadian-only, so it now reads "Asks for banking, ID numbers or passwords".
- LICENSE.md: new §18, "Community alerts", added to the clauses that survive.

### Not yet tested
- The Android alert screen, notification and group invite cards are syntax-checked only. They need a build in Android Studio (see `TREELINE_ANDROID_UPDATE.md`).

## Build 44 (Android 0.25.0): a side menu, Jobs on its own, buttons that match the theme

**A menu down the left side, instead of the tab bar.** Like the desktop app's sidebar, it holds:
- the name over the row of trees;
- the six places: Home, Messages, Voices, Market, **Jobs** and People;
- the theme picker, "Lock now" when the app lock is on, and "Made in Canada by JGG".

It slides in from the ☰ button in the header and tucks away again, so screens get the phone's full height. Back closes it first. Swiping can close it but not open it, because a swipe from the edge is Android's own back gesture. An open conversation still takes the whole screen.

**Jobs is its own place, as on desktop.** The For sale/Jobs switch at the top of Market is gone.

**Main buttons look the way they do on desktop:**
- Autumn: a maple-to-amber gradient;
- Northern Lights: an aurora gradient;
- Winter: maple red.

Before, they were one flat colour, so Sell, Post and the rest looked like plain red blocks in Autumn. All 32 main buttons now use one shared `TlButton`. On/off switches use the theme's green, not the button red.

**Moved:** the theme picker and the maker mark moved from People into the menu, where the desktop has them. Text that said "the People tab" now says "People".

## Build 43 (Android 0.24.0, desktop 0.25.2): Android UI audit

A screen-by-screen review of the Android app against the desktop app. Most problems came from a few root causes.

**Colours.** Material 3 colours many things from slots the theme never set: the tab bar's selection pill, dialogs, menus, chips, switches and segmented buttons. Unset, they fell back to Google's default purple scheme. Every slot now comes from the Treeline theme.

**Room for content.**
- **Header:** 60 dp instead of 100. The logo and wordmark are on the left, the trees along the right, with a hairline under it.
- **Home:** the composer is one tidy line until tapped; it opens for a quote, and a draft stays when closed. The filters are one row, with "Met only" as a chip instead of a checkbox row.
- **Market:**
  - one Sell button with a menu (something, or an app);
  - For sale/Jobs is a slim segmented switch;
  - the filters are one row;
  - the safety notice shows its main line, with the rest under "More".
- **Jobs:** the same. "Never pay to get a job" always shows; the details open with "More".

**Keyboard.** The message box used to float above the keyboard with a gap the height of the tab bar, and elsewhere text boxes could be hidden behind it. The keyboard is now handled once for every screen. An open conversation takes the whole screen, without the tab bar, like any chat app.

**Overflow and alignment.**
- **Market grid:** two columns on 360 dp phones; before, they got one column of very large cards.
- **Listing photos:** sized to the dialog, instead of a fixed 320 dp that was wider than it.
- **Voices:** the six reactions are 44 dp circles that wrap, where before the last one was cut off. Long names in Space comments are shortened. "I'm OK to speak" sits under the recording notice instead of squeezing it.
- **Posts:** react, comment, repost and quote are compact icons with counts, lined up with the post text, instead of loose text buttons wrapping onto two or three lines.
- **Messages:** bubbles show a short time (and ✓ / ✓✓). Tap one for the full sent, received and delivered times. Bubbles have chat-style corners, and the message box is rounded.

**App lock cover (Android).**
- **Fully opaque:** it was 80% opaque in the dark themes, so the screen behind showed through faintly.
- **Branded like the desktop:** the theme's sky, the logo, the "Treeline / SOCIAL" lockup, a Locked badge, the forest and the maker mark.

**Also fixed:**
- People has a "SETTINGS" heading over the wallet, app lock, theme and mesh sections.
- A repeated `@OptIn` annotation on the deal card (from build 39) would have stopped the build.
- The job warnings on both apps said "SIN", a Canadian term. They now say "government ID number".

## Build 42 (desktop 0.25.1): a themed lock screen

The lock screen now looks like Treeline:
- **The theme's own sky:** the sunset glow in Autumn, the aurora drifting over stars in Northern Lights, snowy daylight in Winter.
- **The sidebar's forest:** the same treeline runs across the bottom, full width, with maples in Autumn and snow in Winter.
- **A frosted-glass card with the brand:** the logo with a slow glowing pulse, and the "Treeline / Social" lockup in the theme's gradient.
- **Accents that follow the theme:** the "Locked" badge and the PIN box's highlight match the Unlock button (orange in Autumn).
- "Made in Canada by JGG" sits at the bottom.

Motion stops when the computer asks for reduced motion.

**The theme now shows at start-up.** The lock screen used to show the plain default colours, because the theme is read from your settings, and those only open once the PIN does. The app now keeps a copy of the theme's name in its local web storage. That's all it keeps there, and only the name.

## Build 41 (Android 0.23.1): logo, header and launcher icon

- **Header on every tab, as on desktop:** the logo and "Treeline" wordmark (Noto Serif, in the theme's gradient with a soft glow for Autumn and Northern Lights, dark green for Winter) standing over the row of trees. Before, only Home had the trees and nothing had the logo. It hides while a conversation is open, to leave room for the keyboard. (`BrandHeader` in `ui/Nature.kt`.)
- **Adaptive launcher icon:** the old icon was only flat PNGs, which Android 8+ launchers shrink into a white circle or replace. The icon is now a proper adaptive icon:
  - a dark background layer;
  - the trees and sun as a vector foreground, traced from the desktop icon and sized to the safe zone, so round, squircle and square masks never clip it;
  - a monochrome layer, so it follows the wallpaper colours when themed icons are on (Android 13+).
  The round icon is set too.
- The header logo is the same vector (`res/drawable/treeline_logo.xml`), so it stays sharp at any screen density.

## Build 40: keeping a crowded mesh from overloading

**Chat keys no longer flood the mesh.** Chat keys are what people need to message each other. Before, every device passed on every key it received, even ones it already had, and only the 7-hop limit stopped it. Each meeting set off copies that multiplied at every hop:
- 6 devices meeting in a ring sent 22,000 to 27,000 key messages;
- 8 devices that all knew each other couldn't finish meeting in over four minutes.

Now a device passes a key on only the first time it sees it. The same 6 devices send about 120 (`tests/crowd.rs`).

**Compare first, then send what's missing.** Before, two devices that met sent each other everything they held, every time: posts, vouches, profiles, chat keys, reactions, listings, ratings, flags and carried sealed mail. Now:
1. Each sends a summary of about 1.4 KB: 256 buckets, each with a count and a checksum.
2. For buckets that differ, each lists the 8-byte ids it holds there.
3. Each then sends only what the other lacks.

Vouches, profiles and chat keys go first, so posts still land as trusted. Each bucket is answered once per meeting, so a device can't make another send everything again and again.

| 30 devices on Bluetooth, 120 links dropping and coming back | Before | After |
|---|---|---|
| Traffic from coming and going | 78 MB in 237,768 messages | about 350 KB in 576 messages |
| First meeting | 50 MB | 50 MB |
| Every device has every post | yes | yes |

**Older devices still work.** A device from before build 40 never sends a summary. After 5 seconds it gets the old full catch-up, and it skips the new messages the way older devices skip any new message type.

**Per-neighbour limits** (`crates/treeline-net/src/guard.rs`). The existing limits are per author. These are per nearby device:
- **Packets:** 60,000 at once (a full catch-up fits), then 100 a second. Anything past that is dropped unread.
- **Forged signatures:** each packet or chat key with a bad signature is a strike. 30 strikes within 10 minutes and that device is ignored for 15 minutes; its data is dropped unread, even if it says hello again. Things that merely don't decode aren't counted, because that's how a newer version's features look to an older device.
- **Photos and videos:** one device can fetch the same file from you at most once a minute (retries still work), and at most 512 MB at once, then 256 MB an hour.

**Limits that remain:**
- A device that restarts Treeline gets a new session id, and so a fresh allowance.
- The first meeting of a crowd that has never synced still has to move everything once.
- Devices from build 39 and earlier still pass on old keys. The flood fades as people update.

Run `CROWD_N=30 CROWD_MOVES=120 cargo test --release -p treeline-net --test crowd -- --nocapture` for the table above. The default (10 devices) runs in the normal test suite.

## Build 39: a harder app lock, wallets for getting paid, finishing touches

**App lock, desktop: your keys are now locked with the PIN**
- Turning the lock on seals your identity keys and your message key (the one your private messages, deals and bought apps are sealed with) under a key made from your PIN with Argon2id. Argon2id is slow and memory-hungry on purpose: 64 MiB and 3 passes for every guess.
- The plain key files are overwritten and removed. Without the PIN, someone with the computer's files can't read your private messages or post as you, and deleting the lock file doesn't get them in. A changed lock file won't open.
- PINs are now 6 to 64 characters (passphrases welcome). Wrong tries still bring growing pauses.
- When Treeline starts, it waits for the PIN before joining the mesh. After that, locking only hides the screens and everything keeps running.
- **There's no way around a forgotten PIN.** You can only start fresh with a new identity. The settings and the lock screen both say so.
- A lock set up in build 38 (a screen-only PIN) isn't carried over. Turn the lock on again.

**App lock, Android**
- Accepts only strong (Class 3) biometrics or the phone's PIN, pattern or password on Android 11+. On Android 9 and 10, which can't pair the two, it accepts any biometric the phone itself trusts, or the PIN.
- The lock cover is now a window of its own, so it sits above any dialog that was open. Back sends Treeline to the background instead of revealing it.
- On Android 13+ the app switcher shows a blank card while the lock is on, and screenshots still work. Older versions keep the "Hide in recent apps" switch.

**Wallets, for getting paid**
- People › "Your wallet, for getting paid": a coin and address kept on this device only, never posted.
- In a private conversation, the wallet button sends it to the other person. They see the address and a QR code drawn on their own device, with a reminder to check it before paying.
- Job posts deliberately don't carry a wallet: a QR code on a post is what "send a deposit here" scams use.

**Android layout:** rows that could overflow a narrow (360 dp) phone now wrap:
- the receipt and message buttons on a deal (long names are shortened);
- the flag form's buttons;
- the pairing buttons;
- the tags on job cards.
The conversation header shortens long names to make room for the wallet button.

**Wording that fits everywhere:** the job and scam warnings no longer name one province or one country's agencies:
- "In many places it's against the law to charge anyone a fee for hiring them…"
- "Report it to your local police and your country's fraud reporting service."

The licence keeps its governing-law clause.

**Made in Canada by JGG:** a small Canadian Red Ensign and "Made in Canada by JGG" in fine print. On desktop it's at the bottom of the sidebar; on Android, at the bottom of the People tab.

## Build 38: Jobs, scam flags and the app lock

**Jobs**
- A Jobs board, built on the same footing as the Market: posts travel from device to device, last 30 days, can be renewed, marked **filled** or taken down, and show the poster's reputation.
- A job post has a title, the poster's own words for the kind of work, how many people are needed, **the pay** (required: a wage, a range or a flat fee, since BC job ads must give the expected pay), where and when (optional), a description, an optional email to apply to, and up to 4 optional photos.
- People apply by email or a private Treeline message. No resumes, documents or money travel through Treeline, and jobs don't take offers.
- Before posting, the poster confirms the job is real and legal, pays at least minimum wage where that applies, charges nobody to apply, and doesn't discriminate. A warning that an email address in a post is public and can't be taken back sits under the email box.
- A standing warning on the Jobs board: never pay to get a job (illegal in BC), and don't hand over your SIN, bank details or ID until you've met the employer.
- Desktop: a Jobs tab. Android: Jobs sits beside "Things for sale" at the top of the Market tab (a phone has room for five tabs).

**Scam flags (jobs and things for sale)**
- Anyone can flag a job or listing as a possible scam, picking reasons (asks for money up front; asks for banking, SIN, ID or passwords; too good to be true; fake; wants to move to another app; illegal, stolen or unsafe; spam; something else) and adding a short note.
- Flags travel like ratings. Cards show "⚠ Flagged by N", and the post shows the reasons with counts, the notes, and how many come from people you trust.
- Each person counts once and can update or take back their flag. Flags from people you've blocked don't count. A crowd of made-up accounts can't push out flags from people you trust. Posters can't flag their own posts.

**App lock**
- Only the screens lock. Treeline keeps running underneath, so messages keep arriving, posts keep travelling and Spaces keep playing. Notices don't pop up over the lock.
- Android: uses the phone's own screen lock (fingerprint, face, PIN, pattern or password). It locks as soon as you leave Treeline, or after 1, 5 or 15 minutes away. There's an optional "hide in recent apps" switch, which also blocks screenshots. Turn it on under People › App lock.
- Desktop: a PIN (4 or more characters). It locks when Treeline starts, after 1, 5, 15 or 60 minutes without use, or with "Lock now". Wrong tries bring growing pauses. If you forget the PIN, delete the `applock` file in Treeline's data folder. The lock keeps out someone using your computer, not someone who can read its files.

**Fixes**
- Market › My listings no longer shows job posts. A listing without a photo can't be put up for sale; job posts may have none.
- Desktop dialogs opened from inside a listing (the Market terms, now also the flag form and the job terms) were drawn behind the listing. They now open on top.

**Licence:** new sections 15 (Jobs), 16 (Scam flags) and 17 (App lock).

## Build 37: receipts for market deals

When a seller accepts an offer (which marks the item SOLD), both people get a receipt, made from the deal they both signed.

- **What it shows:**
  - the item (and the app's package and version, for an app);
  - the asking price as listed, and the agreed terms in the buyer's words;
  - both people's names and IDs;
  - when the offer was made and when it was agreed;
  - a receipt number and the deal's full fingerprint.
- **Checked:** Treeline checks both signatures when it shows the receipt and says "Signed by both", or warns if they don't check out.
- **Where:** Market › Deals has a "Receipt" button on every agreed deal. The buyer's notice that the offer was accepted points to it.
- **Saving:** "Save receipt" saves it as a small web page to keep or print. On desktop you pick where it goes; on Android it goes to Downloads/Treeline.
- **Honest about payment:** Treeline doesn't handle money, so the receipt says payment was arranged between the buyer and seller and that Treeline can't confirm it. It also says Treeline isn't a party to the sale, that it's not a tax invoice, and that nothing in it limits anyone's legal rights.
- The price and names are kept as they were when the deal was made, so the receipt stays the same after the listing runs out or someone changes their name. Deals agreed before this build still get a receipt, without the asking price.

## Build 36: two fixes found while taking screenshots

- **Desktop, Market › Deals:** the screen redrew itself whenever anything happened on the mesh (every few seconds when another device is in range). That cleared the "all sales are final" tick box, a half-typed decline reason and a rating note, so a seller could tick the box and still be told to tick it. What you're in the middle of now stays put through redraws. Android wasn't affected.
- **Buyer's deal card:** it showed the seller by their short id ("ea095827") instead of the name on their listing. New offers now show the listing's name.

## Build 35: audit of the marketplace, deals and app store

**Shield's app check**
- The app reader no longer copies names and text out of the manifest up front. A crafted app could point thousands of entries at one huge string and make Treeline run out of memory. Since buyers check the app again when it unlocks, a dishonest seller could have used that to crash a buyer's Treeline.
- More tricks refused:
  - a fake end-of-archive record hidden in a ZIP comment;
  - a file stored under a different name from the one the directory lists;
  - files that overlap each other or the signing block;
  - an attribute given twice (Android reads one, a checker might read the other);
  - two package names;
  - absurdly long names.
- Shield now looks at what each file *is*, not only what it's called:
  - Android code renamed to look like a font or data file is refused;
  - native programs outside `lib/` are refused;
  - ZIPs tucked inside the app are opened and refused if they contain code (a ZIP of pictures is fine).
- The size limit now reads 60 MB everywhere.

**Deals**
- A seller keeps at most 3 open offers from any one person, and one per listing, so nobody can bury a seller in offers.
- When the deal list gets long, declined and taken-back offers are trimmed before agreed deals.
- A sold app's key is sent again each time the seller opens Treeline, for 30 days, in case the first message was lost. The seller's device also keeps the locked app for those 30 days, even if the listing is taken down.
- If a buyer's device got the listing without its app details (they travel separately), the details are filled in when they arrive, so the app still unlocks.

**Reputation**
- At most 300 ratings are kept about any one person, and only each rater's newest word about them. Floods from made-up accounts can't push out ratings from people you trust.
- Notes from people you've vouched for are shown first.
- A reputation made only of strangers' ratings now says they're easy to fake.

**Wallets**
- Web links are refused as wallet addresses, so a listing's QR code can't send buyers to a fake payment site. Payment links like `bitcoin:` still work.

## Build 34: the app store

Sellers can now sell Android apps in Market, using the same offers, "all sales are final" agreement and reputation as everything else.

- **Shield checks every app first.** Treeline reads the APK with its own parser (no outside scanners). It refuses apps that aren't signed, that are damaged or use zip tricks, that hide extra code (dex, jar, apk or exe files tucked inside, or native libraries outside `lib/`), that can install other apps, or that ask to be a device administrator. Known-bad hashes and patterns in Shield's rules are refused too.
- **Every permission needs a reason.** Shield reads the permissions from the app itself, so they can't be left off. The seller has to write why the app needs each one, plus instructions for installing and using it, or the listing is refused. Buyers see every permission with the seller's reason, and risky ones are flagged.
- **The app travels locked.** The APK is locked with a random key before it leaves the seller's device, so it can spread peer to peer without anyone being able to open it. When the seller accepts an offer, the key goes to the buyer privately, and the app unlocks on their device.
- **Checked again on arrival.** Before the buyer can save it, Shield checks the unlocked app is exactly the one that was listed: same file, same package, same signer, same version and the same permissions. If anything differs, it's refused and the buyer is warned.
- **Saving.** On desktop, "Save the app (APK)" in Deals. On Android, "Save the app to Downloads" (Downloads/Treeline), then open it from Files to install; Android checks it again.
- Apps can be up to 60 MB. Screenshots take the place of photos (1 to 4).
- The licence's Marketplace section has a new part on apps.

## Build 33: agreeing a sale, reputation, and "all sales are final"

- **Agree to buy.** On a listing, the buyer writes the terms they've
  agreed with the seller (price, when, where), ticks **"I understand all
  sales are final"**, and sends the offer. It travels privately, inside
  their end-to-end encrypted conversation. The buyer signs it, and only a
  salted fingerprint of the terms is in what's signed, so the words stay
  between the two of them.
- **Accept or decline.** The seller sees the offer in Market › Deals (with
  a count on the tab), with the buyer's name and reputation. Accepting
  also needs "all sales are final" ticked. It signs the deal (now signed
  by both), marks the listing **SOLD** for everyone, and turns down any
  other offers ("Sold to someone else"). Declining can give a reason. The
  buyer can take an offer back until it's answered. Each step also shows
  as a line in their conversation.
- **Reputation.** Once a deal is agreed, each side can rate the other 👍 or
  👎 with a short note (and change it later). Ratings are public and carry
  the signed deal, so only the two people in a real deal can rate it.
  Reputation counts each person once, shows how much comes from people
  vouched for, and leaves out anyone you've blocked. It shows on listing
  cards, in the listing (with recent notes, and a warning if bad
  outweighs good), on offers, and on profiles. Ratings last a year.
- **Caution and terms.** A notice on the Market and on every listing
  that's for sale: message the seller to check it's still available
  before you travel or pay, meet somewhere public, and all sales are
  final. A **Market terms** sheet says Treeline isn't part of any sale,
  never handles money, and that all sales are final. The full text is
  section 14 of LICENSE.md.

Desktop 0.20.0, Android 0.18.0.

## Build 32: the Market

A new **Market** tab, on both apps: people put things up for sale and
others nearby see them. No money moves through Treeline.

- **A listing** is 1 to 4 photos, a name, a price in your own words
  ("$40", "Free", "Trade for a bike") and up to 1,000 characters of
  description. Shield checks every photo.
- **Crypto, if you want it.** A seller can paste a wallet address and say
  which coin. Buyers see the address as text and as a QR code drawn on their
  own device, with a Copy button and a reminder to check the address with
  the seller first. Only plain address characters are accepted, so nothing
  can hide in it.
- **Message the seller.** Each listing carries the seller's chat keys, so a
  buyer who has never met them can still send an end-to-end encrypted
  message (it arrives as "Not paired back yet", like any first message).
  Sellers' current keys also travel further across the mesh while they have
  something listed, because chat keys change every week or so.
- **Sold or still listed.** The seller marks it Sold (shown with a SOLD tag
  everywhere), puts it back up, or takes it down. Only the seller can: every
  change is signed, and the newest one wins, so an old copy still
  travelling can't undo it.
- **30 days, renewable.** A listing runs out after 30 days unless the seller
  renews it. Your own run-out listings wait in My listings for another 30
  days so you can renew them.
- **Travels like a post:** proof-of-work, the same hop limits, blocking
  someone hides what they sell, at most 20 listings up per seller (every
  device enforces it), and a cap on how many a device keeps. Listings are
  saved and come back after a restart.

Desktop 0.19.0, Android 0.17.0.

## Build 31: jumping around in videos on Linux

On some Linux systems, pausing a video, then dragging or clicking back on
the timeline left the player stuck: the time stayed put and play did
nothing. (It depends on the version of the system's web engine; the
app's videos themselves seek fine in the system's media engine.) The
player now watches for this: if a jump never finishes, or play doesn't
get it moving within a couple of seconds of a jump, it reloads the video
starting right at the spot you jumped to and carries on. It does this at
most twice in a row, so it can't loop, and normal playback never
triggers it. Desktop 0.18.5.

## Build 30: videos replay on Linux

On Linux, a video that had finished couldn't be played again: pressing
play jumped straight back to the end (the Linux web engine's player gets
stuck at the end of a video). The player now resets itself the moment a
video finishes, so play starts it from the beginning, as many times as
you like. This is the one player used everywhere on desktop: the
timeline, quoted posts, DMs and group chats. Android uses its own player,
which already starts again from the beginning. Desktop 0.18.4.

## Build 29: audit pass

All tests and lint pass. Fixed:

- **Private files couldn't be blocked by someone else any more.** Photos,
  voice notes and files in DMs and groups were tracked by the file's hash
  alone. Someone who knew a file's hash (a picture going round, say) could
  send junk pieces for it first, and your friend's copy of that file would
  then never arrive; two people sending you the same picture at once had
  the same problem. Each file is now tracked per sender and chat, and no
  one sender can take more than 8 of the 48 slots for half-arrived files.
- **Android: picking a huge file no longer freezes or crashes the app.**
  Attachments and badge pictures were read whole on the main thread with
  no limit; now they're read in the background and anything over 25 MB is
  turned away with a message.
- **Android: opened PDFs and text files don't pile up** in the shareable
  cache folder; only the one being opened stays.
- **Recordings:** when a second recording of the same Space on the same day
  is saved as "… (2).mp4", the app now reports that real name.

Desktop 0.18.3, Android 0.16.3.

## Build 28: everyone on the logs

Everyone in Voices now sits on the logs, the stump or the flat boulder
round the fire. The five people who were drawn squatting or kneeling
were redrawn in sitting poses (legs down, knees hugged, or one knee up
on the log). The one person in a wheelchair pulls up beside the log
in the chair. Your choice of person stays the same; only their pose
changed. Desktop 0.18.2, Android 0.16.2.

## Build 27: sitting where they should

People in Voices now actually sit on things. Each place round the fire has
a seat (the top of a log, the stump, the flat boulder bottom-left) and a
patch of ground in front of it. People drawn sitting with their legs down
sit on the log or stump with their feet on the ground; people drawn
sitting, kneeling or squatting sit on the ground in front, leaning back
against the log. Everyone is placed by the point where they touch what
they sit on (tools/figures/seats.json), not by the bottom of the drawing,
and people further back are drawn a little smaller. Same on both apps.

Desktop 0.18.1, Android 0.16.1.

## Build 26: people around the fire

Speakers in Voices are now drawn as illustrated people instead of the
boxy figures: hand-drawn by illustrator Pablo Stanley (Open Peeps, CC0,
free for any use), lit by the campfire (warm on the side facing the
flames), every one of them turned towards the fire. Whoever has the floor
glows like an ember.

- **You around the fire:** pick which of 12 people sits for you (People →
  Your profile). It travels in your profile card, so everyone sees your
  choice. Until you pick, one is chosen for you.
- **Name tags** show your picture badge (or initials), first name and role;
  the full name is on hover. Neighbours' tags take turns high and low, and
  the host's "To audience" button appears when you point at (or, on a
  phone, tap) someone, so tags no longer run into each other.
- **Spots spread out** round the fire: both logs and the stump, six on
  stage, nobody crowded on the right any more.
- The figure choice rides in the profile card as a badge id older versions
  ignore ("figure-07"), alongside up to three icon badges. Someone with
  three icon badges *and* a chosen figure won't show their card on devices
  still on build 25 or older until those update.
- The drawings are built for both apps by `tools/figures/build.py`, which
  reads the art package as text only (never runs its code).

Desktop 0.18.0, Android 0.16.0.

## Build 25: messages from someone you haven't paired back

**Fixed:** if only one side scanned the other's code (say your phone scanned
the computer's), a DM from the phone arrived on the computer, raised the
badge, and then had nowhere to show: the conversation list only listed
people you'd paired with or named. Both apps had this.

Now anyone who has messaged you appears in Messages (newest first, with the
last message), marked **"Not paired back yet"**. Open it and you'll see their
check words: compare them with "Your check words" on their People tab, and
tap **They match** to pair back (which also vouches for them, since you
checked in person). Until then you can still read and reply; it's end-to-end
encrypted either way. Pairing back just confirms it's really them.

Desktop 0.17.1, Android 0.15.1. LICENSE.md and THIRD_PARTY_NOTICES.md added.

## Build 24: photos, videos, files and voice notes in DMs and group chats

**In private messages** you can now send:

- **Photos and videos** (from the gallery, or take one with the camera on a
  phone), **files** (PDF, text), and **voice notes** (🎙, up to 3 minutes).
  Up to 4 files and 3 MB together per message (videos are shrunk first, so
  a short clip fits; post longer ones on the timeline).
- **How they travel:** inside the conversation's own end-to-end encryption
  (Olm for a DM, Megolm for a group), in pieces, as sealed mail like the
  messages. So they cross phones that can't read them or tell who they're
  for, and reach someone who isn't around yet when they come back in range.
  The message shows "on its way" until every piece has arrived.
- **Never public:** a private file is never put in the public media store,
  so nobody can ask for it by its fingerprint. On your device it's kept
  sealed under your chat key, like the history, and removed when no
  message points to it any more.
- **Shield checks every file** before it's sent and again when it arrives,
  exactly like the timeline.

**On the public timeline (Android)** the 📎 button now offers: a photo or
video from the gallery, **take a photo**, **record a video**, or **any file**
(PDF, text). Before, only gallery photos and videos could be picked.
Received PDFs and text files open in another app with a tap.

**Fixed:** group mail that arrived before the "you're in this group" notice
was dropped for good (a phone carrying both hands them over in any order).
It's now kept and opened once the notice arrives. This could lose ordinary
group messages too, not just files.

Older chat history files are read and upgraded. Devices on build 23 or
older see a message with a file as text only. Desktop 0.17.0, Android 0.15.0.

## Build 23: Space recordings you can keep

Recording a Space now really records it. Before this build the record
switch only showed the banner and asked speakers for their OK; no file was
ever made.

- **What you get:** a video (MP4, 640×360) of the Space's stage: the title,
  a red **REC** timer, everyone on stage with their picture badge (or
  initials) and name, and a glowing ring on whoever is talking at that
  moment, with "Ana is speaking" along the bottom, in your theme's colours.
  The sound is everyone who spoke, in order, as heard in the room.
- **Where it goes:** saved on the host's device only, never posted.
  Computers: **Videos/Treeline**. Phones: **Movies/Treeline** (shows up in
  the gallery; Android 8–9 keep it in Treeline's own Movies folder). The
  name is like `Treeline Space – Harbour update – 2026-11-21.mp4`.
- **How it's made:** the host's device keeps a copy of every voice packet
  in the room while recording is on (they're already signed and checked on
  the way in), placed by when each was spoken, not when it arrived. When
  the Space ends, the video is put together in the background (a few
  seconds for an hour) and saved. It's drawn by the app rather than screen-
  grabbed, so it works with the phone in a pocket or locked, needs no
  screen-capture permission, and comes out small (about 30 KB a minute when
  the stage doesn't change much, plus the sound).
- **Recording off and on again** in the middle leaves the off part out: one
  file, no gap. Long silences while it's on are kept, so the timing is true.
- **Who sees what:** listeners see "This Space is being recorded by the
  host" and must tap "I'm OK to speak" before their mic opens (as before).
  The host sees "Recording · 12:34" counting up. Listeners never get a copy.
- **If the app closes** before the video is saved, it's kept privately
  (owner-only) and saved the next time the app starts. If nobody spoke
  while recording was on, the host is told there was nothing to make.
- Up to about 4½ hours of voice per Space.
- The video passes Shield, so the host can share it later like any video
  (videos you post are still capped at 5 minutes).

Desktop 0.16.0, Android 0.14.0.

## Build 22: security and privacy audit

A full pass over everything that sends, receives, stores or shows data. No
new features; fixes and new safety tests only. Desktop 0.15.1, Android 0.13.1.

**Fixed**

- **Encryption library updated.** vodozemac (the Olm/Megolm code behind DMs
  and group chats) moved to 0.11.2, which fixes two published advisories
  (RUSTSEC-2026-0451, RUSTSEC-2026-0510). Saved chats read as before.
- **Nobody on the internet can open a link to you.** The WLAN mesh used to
  accept a connection from any address, so a computer with a public address
  or a forwarded port would answer strangers online. It now only accepts,
  and only answers discovery from, devices on the same local network
  (home/office Wi-Fi, hotspots, Wi-Fi Direct, link-local, 100.64/10). Your
  IP never leaves the local network; relays you add by hand still work.
- **Files are owner-only from the first byte.** The keys, chat key, chat
  vault, profile and everything carried are written owner-only (0600)
  inside an owner-only folder (0700), via a temporary file and a rename,
  so a crash or a full disk can't leave a half-written file. Before, the
  files were briefly readable by other accounts while being written.
- **A damaged key file is never quietly replaced.** If the identity or chat
  key file can't be read, it's set aside (`*.unreadable-<time>`) instead of
  overwritten, so the old keys can still be recovered.
- **The desktop page can't pick file paths any more.** Choosing a file to
  attach, a badge picture, or where to save something now happens in a
  native window opened by the app itself; the page has no file-dialog
  permission at all. The suggested name for a saved file (which a stranger
  chose) has folders, leading dots and odd characters stripped.
- **Memory limits on media.** At most 64 MB of photos/videos being fetched
  at once and 384 MB kept in memory; the rest waits its turn. A fetch that
  makes no progress for 30 minutes is given up. A message or profile naming
  an impossible size (say 4 GB) is ignored.
- **Reaction flooding.** At most 50,000 reactions are kept, and people you
  haven't vouched for share one allowance, so a crowd of fake accounts
  can't fill a phone.
- **Space reactions** must be fresh (no replaying old ones) and are limited
  to 3 a second per person, so one listener can't flood the room.
- **Hostile numbers.** A Space packet with an extreme timestamp, or a video
  file with huge box sizes, could make the arithmetic overflow. Both are now
  checked.
- Discovery and Space bookkeeping maps are capped, so a flood of fake
  beacons or comments can't grow them without limit.

**Checked and fine**

- Every network frame has a size limit (128 KB frames, 96 KB packets,
  bounded reassembly per neighbour); stores are capped (2,000 sealed
  envelopes, 4,096 profiles, posts per policy).
- Every signed thing uses its own label (posts, comments, reactions,
  vouches, profiles, chat keys, each Space message), with strict
  signature checks, so a signature can't be reused as something else.
- The desktop UI never turns received text into HTML (text only, strict
  content security policy, no remote or inline scripts).
- Android: no backups, internal parts not exported, notifications show
  only counts, Messages blocks screenshots, nothing is logged.
- No IP addresses on screen or in status, ours or anyone's. Addresses are
  only passed to a Bluetooth neighbour to set up a faster local link, and
  only private ones.

**New tests**

- `shield/tests/fuzz.rs`: 6,000+ corrupted photos, PNGs, voice clips and
  videos plus random noise; Shield must answer every time, never crash.
- `net/tests/hostile.rs`: a stranger replays and corrupts every frame of a
  real conversation (posts, comments, reactions, profiles, chat keys, sealed
  DMs and group messages, Spaces) at a victim 40 times over. No crash, no
  fake posts, no opened mail, still working afterwards. Plus the media
  memory budget.
- `net/tests/routing.rs`: posts, comments, 👍👎🖕, DM and group reactions
  across two hops and a late arrival. Counts agree everywhere, comments sit
  under their post, private things reach only their people.
- `app/tests/files_private.rs`, and a test that internet addresses can't link.

**What's left (can't be fixed in the app alone)**

- The keys are protected by file permissions, not hardware. Anyone who can
  read your account's files (or a rooted phone) could copy them. Moving
  them into the Android Keystore / OS keyring is the next storage step.
- Some libraries under the desktop window (GTK, from Tauri) are marked
  unmaintained upstream. None of them touch network data.
- On a local network, other devices can see that a Treeline app is running
  (that's how discovery works). Use Offline mode on networks you don't trust.

## Build 21: reactions and comments on posts, reactions in chats

**On the public timeline**, every post now has:

- **👍 👎 🖕 with counts**, public for everyone to see. One reaction per
  person per post: tap another to change it, tap yours again to take it
  back. A reaction is signed and carries a little proof-of-work (so counts
  can't be pumped up for free), travels with its post over every radio and
  store-and-forward, melts when the post does, is saved across restarts,
  and isn't counted from people you've hidden. Bots can't react.
- **💬 Comments**, tucked under the post: tap the bubble (it shows how many)
  and the comments open underneath with a box to write one. Comments are
  short signed replies (up to 600 characters) that travel and get saved like
  posts, melt with the post they're under, stay off the main timeline, and
  can get 👍 👎 🖕 too. They have their own allowance (20, then a 3-minute
  wait), so a conversation doesn't use up your 7 posts.
- Reactions and comments on a repost go to the original.

**In DMs and group chats**, messages get the same 👍 👎 🖕: hover a message
on the desktop (long-press on Android) to react; counts show under the
bubble. They travel end-to-end encrypted inside the conversation (Olm for
DMs, Megolm for groups), so only the people in it see them, and they're
saved in the encrypted chat vault.

Older save files (posts carried, chat vault) are read and upgraded.
Devices on build 20 or older skip reactions and chat reactions but still
show the comments (as posts). Desktop 0.15.0, Android 0.13.0.

## Build 20: comments in live Spaces

A public comment section in every live Space, for the audience (and
speakers and the host) to write in while people talk:

- **Everyone in the Space sees every comment**: it travels through the
  Space's own tree (host, listeners, and listeners passing it on, over
  Wi-Fi or Bluetooth), each signed by its author.
- **Gone when the Space ends**: comments are kept in memory only, never
  saved, never posted to the timeline. Leaving or ending clears them.
- **The host decides**: "Audience comments" in the host's controls turns
  them on or off for everyone (on by default). It's part of the host's
  signed room state, so while it's off nobody can post, and every device
  in the Space drops comments that try anyway.
- **Kept tidy**: up to 280 characters of plain text, one comment every few
  seconds per person (enforced by every relay, not just the sender's app),
  no AI keys, people you've hidden don't show up, the last 200 shown.
  Names, badges and the maple leaf for people met in person show as on
  posts; tap a name for their profile.

Desktop: the comments sit under the campfire; what you're typing survives
the room redrawing. Android: the same, under the stage.

Spaces changed format for this (the room state carries the comments
switch), so hosts and listeners need build 20 or later.
Desktop 0.14.0, Android 0.12.0.

## Build 19: private messages survive closing and restarting

Private messages and group chats now carry on after the app closes or the
phone restarts:

- **Your conversations are still there**: every DM and group thread, with
  sent/delivered times (up to 5,000 messages per conversation).
- **Encryption carries on where it left off**: the Olm account, every
  conversation's ratchet, group keys (sent and received), receipts and
  replay protection are saved, so new messages keep working both ways and
  a message the mesh hands over again after a restart isn't shown twice.
- **Your chat keys stay the same**, so people who paired with you can still
  reach you. (Before this build each restart made new chat keys. After
  updating, keys change one last time; paired people pick up the new ones
  automatically when your devices next meet.)
- Messages that arrive for you while the app is closed wait on the mesh
  (sealed, unreadable to the phones carrying them) and open when you're back.

How it's stored (`treeline_chat::vault`, `treeline_app::chatvault`):
everything is sealed with ChaCha20-Poly1305 under a random 256-bit vault
key made on first run (`chat.key`, owner-only, in the app's private folder;
never backed up on Android), with a fresh nonce each save; the Olm/Megolm
pickles inside are encrypted again under the same key. A changed file, a
wrong key or another identity's vault is refused. It's saved the moment
anything changes (after each message sent or received), so a conversation's
ratchet never goes back to an older state.

Desktop 0.13.0, Android 0.11.0.

## Build 18: carries on after closing or restarting, runs in your pocket

**Nothing is lost on a restart any more.** Everything a device carries is
saved to disk (`carried.bin` and `carried-media/` in the app's own folder):
the public timeline (yours and others' posts), profile cards, vouches,
sealed mail it carries for others, and the photos, clips and picture badges
those point to. It's saved every 10 seconds while it changes, straight away
when the app goes to the background or a window closes, and when going off
the mesh. When the app starts again, everything is checked again
(signatures, proof-of-work, hashes; a file edited on disk doesn't get
back in), anything past its 7 days is dropped, and the rest goes back to
being passed along to whoever comes into range.

**Android, phone in your pocket:**
- The mesh keeps running in the background with the screen off (foreground
  service; CPU lock renewed every minute while running).
- The notification shows who's nearby and how many posts you're carrying,
  and has a **Disconnect** button. Disconnecting takes the phone off the
  mesh (Bluetooth, Wi-Fi Direct and Wi-Fi discovery stop, no links in or
  out) and saves what it carries. Home shows "You're off the mesh" with
  **Reconnect**; People → Your mesh has an on/off switch. The choice is
  remembered.
- After the phone restarts (or Treeline updates), it goes back on the mesh
  by itself, unless you disconnected.
- Some phones pause background apps to save battery even so: People → Your
  mesh offers **Keep running in my pocket** (Android's own prompt), hidden
  once it's allowed.

Desktop 0.12.0, Android 0.10.0.

## Build 17: the same fonts everywhere, text in the theme's colours

- **Fonts.** Both apps now ship their own fonts, so Linux, Windows and every
  Android phone look alike: **Roboto** for the interface and buttons
  (Roboto Medium on buttons, chips and tabs, as Android draws them) and
  **Noto Serif** for headings, names of screens and posts. Both are under
  the SIL Open Font License (desktop: `ui/fonts/`, Android: `res/font/`).
- **Text colours follow the theme** instead of plain white:
  - Autumn: warm parchment text, tan and taupe for secondary text, amber
    headings and names, and a sunset-gradient "Treeline".
  - Winter: deep ink-blue text and spruce-green headings and names.
  - Northern Lights: icy mint text, aurora-green headings and names, and
    an aurora-gradient "Treeline".
  All stay above WCAG AA contrast on their backgrounds.

Desktop 0.11.0, Android 0.9.0.

## Build 16.1: your picture is your avatar; readable Android text

- The round avatar to the left of a name now shows that person's own
  picture (Shield-checked on your device) instead of their initials:
  on posts, quotes, the people list, messages, Spaces seats and profiles.
  Initials are only used until someone's picture arrives, or if they
  haven't set one. The picture is no longer repeated beside the name.
- Android: in Autumn (and Northern Lights) much of the text was drawn
  black on the dark background. Since build 14 the page is see-through so
  the theme's sky shows behind it, and Compose fell back to black for any
  text without its own colour. The theme's text colour is now set for the
  whole app, dialogs included.

Desktop 0.10.1, Android 0.8.1.

## Build 16: your own picture badge

Next to the icon badges, anyone can now pick **their own picture** as a
badge (People tab → Your profile → Choose a picture). It shows as a small
round picture next to their name on posts, quotes, the people list and
their profile.

Shield handles it like any photo, and then some:

1. On your device the picture goes through the full Shield pipeline (real
   type from the bytes, name tricks, signatures, rebuilt from its pixels so
   location, camera data and anything hidden or glued on is gone).
2. It's then cropped to a square and shrunk to 128 × 128, at most 16 KB,
   and those new bytes are checked against the signatures again.
3. Your profile card carries only the picture's hash and size, signed with
   the card, so nobody can swap the picture without breaking the signature.
4. Every device that fetches it checks the bytes match that hash, then runs
   the full Shield pipeline again before showing it. A picture that fails is
   simply not shown.

Because it's tiny, a picture badge (and any media up to 16 KB) can now
cross Bluetooth on its own; bigger photos and videos still wait for a
Wi-Fi link. Your picture is saved with your profile, so others can still
fetch it from you after a restart.

Profile cards changed format for this (`treeline/profile/v2`): build 15
devices skip build 16 cards (and the other way round), so update both.
Desktop 0.10.0, Android 0.8.0.

## Build 15: profiles, badges and bios

Everyone can now fill in a profile on the People tab: their name, up to
**three badges** shown next to it everywhere (posts, quotes, the people
list), a **bio** (up to 280 characters, 6 lines) and, if they want, **where
they're from** (up to 40 characters). Click or tap any name or avatar to
open that person's profile: badges, place, bio, how you know them, and
their posts that are on your device.

How it travels: the profile is a small signed **profile card**
(`treeline_core::profile`), a new packet type next to posts and vouches.
It goes out when you save, is handed to every device that comes into range
(store-and-forward, like posts), and a newer card replaces an older one.
Devices take one change a minute from each person (your app re-sends after
the minute so a quick second edit still lands), keep at most 4,096 cards
(strangers' make way for people you trust), drop cards from people you've
hidden, and refuse cards from bots. Older Treeline versions skip cards and
still read posts.

Badges are decoration someone picked, not proof of anything. The red maple
leaf is not a badge: it still only appears for people met in person or
vouched for, and no card can add it. The 35 badge icons are Material
Symbols by Google, under the Apache License 2.0.

Desktop 0.9.0, Android 0.7.0.

## Build 14: three themes, three scenes

Each theme is now a scene rather than a palette swap (desktop 0.8.0,
Android 0.6.0):

- **Autumn: dusk in a maple forest.** A sunset glow behind the app, warm
  frosted-glass panels, cream selected chips, and a maple-to-ember Post
  button. Red, orange and gold maples stand among the spruces in the
  treeline.
- **Winter: snow, silver and maple red, in daylight.** Snow-white page,
  white cards with soft shadows, a brushed-silver sidebar with a red marker
  on the selected item, silver chips and buttons, and maple-red main
  buttons. The treeline has snow on the branch tips and a snowbank.
- **Northern Lights: a clear night under the aurora.** A near-black sky
  with stars, a green-to-violet aurora behind everything (it drifts slowly,
  and stays still when the system asks for reduced motion), frosted-glass
  panels the aurora glows through, aurora-green buttons and chips, violet
  for the mesh. Maple red only for live and alerts.

Dialogs, menus and toasts stay solid in the glass themes. On Android each
palette has its own main-button colour (`action`), and `ThemeBackdrop`
draws the sky behind every screen.

## Build 13.3: a real treeline

The strip under the Treeline name is now a real spruce treeline instead of
triangles: about 75 trees in three depths (pale and far, middle, dark and
near), each with drooping, uneven branch tiers and a thin spire, standing on
a low forest floor, with a faint evening glow behind them (maple red in
Autumn, cold blue in Winter, aurora green in Northern Lights). The ends fade
out. The shapes are generated once and shipped as plain paths (desktop:
`index.html`; Android: `ui/TreelineData.kt`), so there is no picture to
load. Desktop 0.7.3, Android 0.5.3.

## Build 13.2: no IP addresses on screen

- **The apps never show an IP address,** yours or anyone's. The "Your mesh" panel lists your connections ("Nearby device 1") with an icon for each radio: WLAN, Wi-Fi Direct or Bluetooth. The one in use is brighter, and the others are standing by. Below it, a line says whether you're on Wi-Fi and how many Treeline devices you can hear, as a count.
- **The network check shows counts and reasons only** (for example "Connections that failed: 2 (connection refused)"), never the address it tried.
- **What leaves your device is unchanged:** posts, messages, Spaces and pairing codes never contain an IP address. Addresses are only used underneath, by your device and the device it's directly connected to.

## Build 13.1: the forest campfire picture, with people on the logs

- **The Space scene is now a painted forest clearing** (`apps/desktop/ui/campfire-forest.jpg`, also `res/drawable-nodpi/campfire_forest.jpg` on Android): a fire ring, logs and a stump, a waterfall and an aurora over the mountains. It was shrunk from 3.3 MB to 450 KB.
- **Speakers sit on the logs, the stump and the rocks as people:** a body facing the fire (jacket, arms resting on the knees, mittens, legs and boots in front of the log), with their icon as the head. Jackets come in six outdoor colours, picked per person. Each body is lit warmly on the side facing the fire.
- **Seats line up with the picture at any window size.** The frame keeps the picture's exact shape, and the 9 seats are placed in the picture's own coordinates. The logs fill first, then the stump, the rock by the fire, and the boulders in front.
- **Whoever is speaking** gets an amber glow around their head, brighter firelight on their body, and "Speaking" on their name tag (yours says "Speaking · you").
- The name tags sit above each person's head.
- The picture is the same in every theme (it's a night scene). The rest of the app still follows Autumn, Winter and Northern Lights.

## Build 13: the campfire, properly

Live Spaces now look like a campfire in a forest clearing:

- **A forest backdrop:** stars and a moon over a ridge and two rows of spruce, with one red maple among them. Winter turns it into a snowy clearing under a pale sky; Northern Lights adds an aurora.
- **People sit on logs around the fire,** their icon as their head and a body in their own colour. There are 9 seats: two on the back log, two on each side log, two stumps at the front, and the spot right behind the fire, which is filled last. Any more speakers are counted ("· 2 more on stage").
- **Whoever holds the floor glows like an ember** (a maple ring around their head), their label says "Holding the floor", and the clearing glows brighter while someone is speaking.
- **The fire flickers.** That and the ember glow stop for anyone with "reduce motion" switched on.
- The same scene is drawn natively on Android, from the same tree layout as desktop.
- Fixed: the listener count could draw over the page header when you scrolled.

## Build 12.2: WLAN discovery audit

What was found, and fixed:

1. **A busy discovery port stopped WLAN entirely.** If another program held UDP 47654, the whole WLAN connection failed to start. Now it starts anyway, and the status screen says it can't listen for others and why.
2. **Android sent discovery over mobile data.** When a phone's Wi-Fi has no internet (an offline router or a hotspot, the usual mesh setup), Android sends app traffic over mobile data, so discovery and links never reached the local Wi-Fi. The app now tells the engine which network is Wi-Fi, and every WLAN socket is tied to it (`android_setsocknetwork`).
3. **The multicast lock lived only in the background service.** If that service didn't start, Android discarded every discovery message. The app now holds its own lock for as long as it runs.
4. **Linux firewalls were invisible.** ufw (Ubuntu, when switched on) and firewalld (Fedora, on by default) block discovery in both directions. The desktop now detects them and shows the exact command to open ports 47653–47655. The warning only appears while no other Treeline device can be heard.
5. **No way to see what discovery was doing.** The "Your mesh" panel now has a network check: how many discovery messages were sent and heard, plus any send, listen or connection errors.

**About Wi-Fi Direct:** it never searches by itself. Two devices agree on a group over Bluetooth first. A Linux computer can't host a group, and joins one only when a Wi-Fi adapter is free. So between a Linux laptop on Wi-Fi and a phone, Wi-Fi Direct is expected to stay off; WLAN or Bluetooth carry everything.

**If discovery still fails,** Bluetooth now tells nearby devices how to reach each other on the Wi-Fi in the background, without anyone typing or seeing an address.

## Build 12.1: Spaces over Bluetooth

- **You can now join a Space with someone right next to you over Bluetooth alone.** Before, a Space you were sitting beside showed "too far to listen" whenever Bluetooth was the only link, which was misleading: it really meant "no Wi-Fi link".
- **Wi-Fi is still preferred.** A join asks over WLAN or Wi-Fi Direct first and uses Bluetooth only when nothing faster reaches anyone in the Space.
- **Limits that keep Bluetooth Spaces working:** a device feeds at most two Bluetooth listeners, and someone listening over Bluetooth doesn't pass the voice on over Bluetooth, so there are no chains.
- **No growing delay:** if the Bluetooth link falls behind, voice packets older than about half a second are dropped. You hear a short gap, never a delay that keeps building.
- **Tested** with the real Bluetooth bridge and 3 s of real voice. On a link slower than the voice needs (~9 KB/s), about two-thirds of the sound got through, with the queue capped at ~0.6 s. At ~18 KB/s, still modest for Bluetooth LE at close range, every frame arrived with no queue.
- The Spaces list says "Close by, over Bluetooth" instead of "too far", and the room says when you're listening over Bluetooth.

## Build 12: three themes, the walking trail, and the campfire

- **Three themes**, on desktop and Android, picked in the sidebar (desktop) or on the People tab (Android) and remembered:
  - **Autumn** (the default): dark spruce greens, warm snow-white text, maple red for live things.
  - **Winter**: a light theme for reading outdoors in daylight.
  - **Northern Lights**: deep night blue with aurora teal.
- **Each colour has one job:** green for the brand and actions; maple red for anything live (recording, whoever holds the floor); amber for warnings and problems; teal for the mesh (people nearby, links).
- **Never colour alone:** a connection that's on shows a filled dot and the word "on"; off shows a hollow ring and "off". Readable with red-green colour blindness. Every text colour pairing meets the standard readability level (4.5:1).
- **"Walked here":** each post from someone else says how it reached you, e.g. "Straight from them over Bluetooth" or "Walked here · passed through 3 people · last hop over Wi-Fi Direct".
- **A maple-leaf badge** marks people you've vouched for (it replaces the old ✓).
- **A treeline strip:** evergreens with one red maple, under the brand on desktop and above the Home header on Android.
- **Spaces as a campfire:** whoever holds the floor sits by the fire in the middle with a glowing maple ring, the other speakers sit around it, and the listener count reads "N listening around the fire". The glow stops for anyone who has "reduce motion" switched on.
- The pairing QR code is always black on white, so it scans in every theme.
- Android's status bar icons switch to dark on the light Winter theme.

## Build 11: fixes from the first real-device test (Linux + Android)

What happened: Bluetooth linked a Linux computer and an Android phone, but they never connected over WLAN or Wi-Fi Direct, and joining a Space hung.

- **Devices on the same Wi-Fi now find each other far more reliably.** Discovery goes out on every network interface (a VPN, Docker or a second adapter used to swallow it), and as a plain broadcast as well as multicast, since many routers drop multicast. If one side can't connect to the other (a firewall, say), the other side now tries after 6 seconds.
- **Bluetooth tells nearby devices where to find you on the WLAN.** Once two devices meet over Bluetooth, each sends its Wi-Fi address and the other connects directly. This works even on routers that block every discovery message. Only private local addresses are accepted.
- **Fixed WLAN port 47653.** If your computer runs a firewall, open TCP and UDP ports 47653 to 47655 (see below).
- **Spaces say why they're waiting.** Live voice needs WLAN or Wi-Fi Direct; Bluetooth is too slow for it. The join screen now says so, joins by itself once a Wi-Fi link comes up, and has a Cancel button on Android too.
- **The "Your mesh" panel shows whether this device is on Wi-Fi and how many Treeline devices it can hear** (since build 13.2 as counts and icons, never addresses). That's the first thing to check when two devices won't connect.
- **Fixed: Stop and Cancel when recording a voice note on desktop**, and Stop while a voice clip plays. Those buttons were being redrawn several times a second, and the Linux web view drops a click when the button under the pointer is redrawn mid-click. They now update in place, and the app holds off redrawing while a mouse button is down.
- **Linux Wi-Fi Direct uses a free second Wi-Fi adapter** (a USB one, say) if the computer has one.

### If two devices won't connect over Wi-Fi
1. **Same network?** Both must be on the same Wi-Fi (a computer can be wired to the same router). The panel says "On Wi-Fi · hearing N Treeline devices"; if both are on Wi-Fi but neither hears the other, it's the network or a firewall.
2. **Guest networks and some public Wi-Fi** keep devices from reaching each other ("client isolation"). Use your main network, or a phone hotspot.
3. **A firewall on the computer.** Ubuntu's firewall (ufw) is off by default; Fedora's is on. Open the ports:
   - ufw: `sudo ufw allow 47653:47655/tcp && sudo ufw allow 47653:47655/udp`
   - firewalld: `sudo firewall-cmd --permanent --add-port=47653-47655/tcp --add-port=47653-47655/udp && sudo firewall-cmd --reload`
   - Windows: say yes when asked whether Treeline can use private networks.
4. **Android battery saver** can pause the app in the background. Keep Treeline open for the first test.

### Wi-Fi Direct between a Linux computer and a phone
A Linux computer can't host a Wi-Fi Direct group. It joins the phone's group only if one of its Wi-Fi adapters is free. A laptop on your home Wi-Fi with the phone on the same network uses WLAN instead, which is faster anyway. Wi-Fi Direct matters away from Wi-Fi: phone to phone, phone to Windows PC, or a Linux computer with a second Wi-Fi adapter.

## Build 10: Bluetooth and Wi-Fi Direct on every platform

Treeline now uses all three connections on Android, Linux and Windows:

- **WLAN:** devices on the same Wi-Fi find each other and use it for everything.
- **Bluetooth LE:** finds Treeline devices nearby, with no Wi-Fi at all, and carries posts, messages, vouches and Space announcements. It advertises a random number that changes every app start, with no name and nothing that identifies you.
- **Wi-Fi Direct:** when two devices meet over Bluetooth and aren't on the same Wi-Fi, they agree over Bluetooth who hosts a Wi-Fi Direct group. The other device joins it, and photos, voice and video go over that. Bluetooth stays on as the fallback. A group nobody has used for 3 minutes closes by itself.

All the decisions (chunking for Bluetooth's small packets, who connects to whom, who hosts a group, retries and timeouts) live in one place, `crates/treeline-net` (`bluetooth.rs`, `wifi_direct.rs`), so every platform behaves the same. The platform code only drives the radios:

| | Bluetooth LE | Wi-Fi Direct |
|---|---|---|
| Android | `radio/BleMesh.kt` (GATT server and client, advertising, screen-off scanning) | `radio/WifiDirect.kt` (`WifiP2pManager`): hosts and joins (joining needs Android 10+) |
| Linux | BlueZ (`crates/treeline-radio/src/linux/ble.rs`) | NetworkManager: joins groups, as a temporary connection that's never saved |
| Windows | WinRT (`crates/treeline-radio/src/windows/ble.rs`) | WinRT: hosts groups, and joins them |

Android asks for "Nearby devices" the first time it opens (on Android 12 and older it's called Location, but Treeline never reads your location). The status panel ("Your mesh") shows each connection, and says plainly when something is off or missing.

### What was tested, and what wasn't
- **Tested here (160 tests pass):** the whole radio layer, end to end with real TCP. Two devices meet over a simulated Bluetooth link at the smallest packet size; the post travels over Bluetooth; they agree on a Wi-Fi Direct group (exactly one hosts and one joins); the photo comes over Wi-Fi Direct; and they stay connected when Bluetooth switches off. Also: chunk limits, a full send queue pushing back, the 7-link cap, and offers pointing at public addresses being refused.
- **Compiled here:** the Linux Bluetooth and NetworkManager code. Run on this machine (no radios), it reports "The Bluetooth service isn't running" and "Wi-Fi Direct needs NetworkManager" and carries on over WLAN.
- **Type-checked here, not run:** the Windows code, against the real WinRT bindings (`scripts/check-windows-radio.sh`). The Windows build in GitHub Actions compiles it for real.
- **Not compiled here:** the Android Kotlin code. This workspace can't download the Android tools, so the APK is built by the GitHub workflow, and the first build there may need small fixes.
- **Not run on real radios anywhere yet.** Please try two phones first, then a phone and a PC.

### Radio limits in this build
- **Linux doesn't host Wi-Fi Direct groups** (that needs root access to wpa_supplicant). It joins groups hosted by phones and Windows PCs, and only when its Wi-Fi isn't connected to another network, because most computers have one Wi-Fi radio. Two devices on the same Wi-Fi don't need a group anyway.
- **Windows joins groups only when its Wi-Fi is free**, for the same reason. Hosting works any time. Windows may ask once whether Treeline can accept connections on private networks; say yes.
- **A Linux computer accepts one incoming Bluetooth link at a time** (BlueZ sends a notification to every subscriber, not to one). To work around that, Linux connects out to phones and PCs itself, so this rarely matters.
- **The group passphrase travels over Bluetooth unencrypted.** Someone nearby who caught it could join the group, as one more mesh neighbour. Posts are signed and messages are end-to-end encrypted, so they'd learn nothing new. Encrypting links is on the roadmap.
- **Android joins Wi-Fi Direct groups on Android 10 and newer**; Android 8 and 9 can host only.
- **Linux needs `bluez` installed and running** (most desktops have it) and NetworkManager for Wi-Fi Direct.

## Run it

You need Rust 1.88 or newer.

```bash
cargo test                                   # 161 tests: core, town sim, 28 attack samples, mixed-radio mesh, real sockets, private chat, Spaces with real Opus audio, voice notes, two phones end to end, video shrink and strip, Bluetooth + Wi-Fi Direct end to end
cargo run --release --example town_demo      # narrated walk-through
```

The simulation in `crates/treeline-core/tests/mesh_sim.rs` builds a small town: 6 honest people, a newcomer, and a bot. It checks that:
- a story crosses the whole town
- the newcomer's post reaches the whole town without pairing
- a 50-post bot flood is capped at 7 on every phone, and gets 7 more only after a 3-minute wait
- careless vouchers lose their vouching power
- sock-puppet vouches don't spread
- everything melts on schedule

Measured in this build: a story packet with a photo reference is about 530 bytes, a vouch is about 340 bytes, and proof-of-work takes about 17 ms on a desktop CPU (expect 5 to 10 times longer on a phone).

## Roadmap (next builds)

2. **Group chats:** group encryption (MLS via `openmls`), admin-controlled membership, and machine members with an AI badge that an admin has to invite
3. **Storage:** persistence (SQLite), media chunking and transfer, store-and-forward DMs for people who are offline
4. **Android, next steps:** speaking in Spaces from the background, and testing the radios on many phones
5. **Desktop, next steps:** microphone and speakers for Voices, saving posts and chats
6. **Hardening:** hardware-backed keys (Android Keystore, TPM), tuning the proof-of-work for real phones, and an outside security review

## Known open questions

**Networking (build 2b):**
- **Links aren't encrypted yet.** DMs are end-to-end encrypted, and posts are public and signed. But someone on the same Wi-Fi can see which posts and photos pass between devices. Wrapping each link in Noise is planned.
- **Catch-up sends everything.** When a neighbour comes into range, all shareable posts are sent. That's fine for now, but with thousands of posts over Bluetooth it needs an "inventory" exchange (send only what they're missing).
- **Media is requested from every fast neighbour at once.** Duplicate chunks are ignored, but it wastes bandwidth.
- **WLAN beacons announce that a Treeline device is on the network.** They carry nothing that identifies the person.
- **The test node is throwaway.** It makes a new identity each run and saves nothing.

**Shield (build 2a):**
- **PDFs are inspected, not rebuilt.** A PDF that passes is sent as-is. Rebuilding it from rendered pixels, the way Dangerzone does, needs a PDF renderer and is planned. Until then, PDF viewers' own bugs are still a risk.
- **Rare PDF false alarm:** visible text in an uncompressed PDF that literally reads "/JS" or "/Launch" would be refused.
- **Rules signing key:** signed rule updates need a Treeline rules key. It should be generated once, kept offline, and its public half compiled into the app. That's a release step for you, not something to do on a phone.
- **Signatures catch the known; rebuilding catches the unknown.** Pattern rules only find threats someone has seen before. The real protection is that only photos, voice clips, plain text and checked PDFs are ever carried, and the first three are rebuilt from scratch.

**Core (build 1):**

These were found in the build 1 audit and are left for later builds on purpose:

- **Unsigned hop count:** the hop count isn't signed, so a relay can lower it. An attacker with radios placed around town could stretch an unvouched post's reach a bit further. Dedupe still stops loops, and trusted-post rules don't depend on it.
- **DMs from strangers:** anyone can start an encrypted DM with you. The app should put DMs from unvouched people in a "requests" folder.
- **Trust graph speed:** the trust graph is rebuilt every time a trusted vouch arrives. That's fine for a community of a few thousand, but it needs to be incremental before large meetups.
- **Strict rate limit for friends:** a trusted friend posting more than 6 times in a few minutes gets rate-limited on other phones. Real use may call for a looser limit for trusted people.
- **No un-vouching:** vouches can't be withdrawn yet. You can only flag.
- **Fragmentation:** articles up to 96 KB still need to be split into chunks for Bluetooth. That's the transport layer's job in build 4.

- **Hardware keys:** Android Keystore and most TPMs prefer P-256 over Ed25519. We may need a hardware-held P-256 key that certifies the Ed25519 key.
- **Desktop Bluetooth:** support for advertising as a peripheral varies a lot between adapters on Linux and Windows. Prototype this early.
- **Proof-of-work:** it's a speed bump, not a wall. Rate limits and vouching do the heavy lifting.
- **AI-written text:** a real person posting text they had an AI write can't be detected by any protocol. That's handled by community norms and the mute button.
