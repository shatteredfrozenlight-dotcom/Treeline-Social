# Spaces (live audio rooms)

Public, local live audio, like Twitter Spaces but peer to peer.

## How it works

- **Finding Spaces:** the host's signed announcement gossips over every link, Bluetooth included, up to 7 hops. The Voices tab lists Spaces nearby and marks which are close enough to listen to.
- **Joining:** a listener asks its Wi-Fi Direct and WLAN neighbours "can I listen through you?". The first member to answer becomes its relay. Members accept only while they're fewer than 3 hops from the host, which keeps the delay conversational.
  - **Healing:** if a relay leaves or walks out of range, its listeners find another way in.
  - **Bluetooth:** live audio never uses it. It's too slow for a stream across several hops.
- **The stage:** up to 6 speakers, the host included.
  - **Approval by default:** a raised hand travels up to the host, who approves or declines.
  - **Auto-approve (optional):** brings raised hands straight on stage, for vouched people only unless the host opens it up. Turning it on brings up anyone already waiting who qualifies. When a spot frees up, the next person in line takes it.
- **One voice at a time (the floor):**
  - The host's signed room state names who has the floor, plus an "up next" line.
  - A speaker on stage asks for the floor (**Open mic**). If it's free they get it; if someone is talking they join the line (**Raise hand to go next**). When the holder gives it back (**Close mic**), the first person in line gets it.
  - Every device plays only the floor holder and refuses anyone else's audio, the host's included, so nobody can talk over the speaker, even with a modified app.
  - The host can close anyone's mic or take them out of the line. If the floor holder sends nothing for 15 seconds, the floor passes on.
- **Signed audio:**
  - Every audio packet is signed by its speaker and carries a sequence number and send time.
  - Each device plays audio only from speakers in the host's latest signed room state.
  - Forged, unapproved, duplicate, out-of-date (over 10 s old) or too-far-travelled packets are refused.
- **No bots on the mic:** AI keys can't host, raise a hand or speak. Every device checks this in the signed room state, so even a host can't put a bot on stage.
- **Recording (the host's option):**
  - When it's on, every device shows the red "Recorded by the host" banner.
  - A speaker's device won't send their voice until they've acknowledged the notice.
  - The recording is a standard Ogg Opus file (`OggOpusWriter`) that passes Shield, so the host can share it afterwards.
- **Playback:** each speaker's audio goes through a jitter buffer (120 ms by default). Frames come out in order, and a missing frame becomes a "lost" marker, so the decoder can conceal the gap instead of stalling.

## What the Android and desktop apps provide

The shared engine does everything except touch audio hardware.

| Job | Android | Desktop (Linux / Windows) |
|---|---|---|
| Microphone | `AudioRecord` with `VOICE_COMMUNICATION` (gives echo cancellation) | `cpal` |
| Encode | Opus, 48 kHz mono, 20 ms frames, ~24 kbps (`MediaCodec`, API 29+) | `libopus` |
| Send | one frame per `speak()` call, every 20 ms | same |
| Play | `space_playout()` → decode each speaker (conceal `Lost`) → mix → `AudioTrack` | decode → mix → `cpal` |
| Record | encode the mix and push packets into `OggOpusWriter` | same |
| Background | foreground service types `microphone` (when speaking) and `mediaPlayback` (when listening) | tray app |

**Echo:** when a speaker's phone plays other speakers out loud, its microphone picks them up. Use the platform's voice-communication audio mode, which turns on echo cancellation, or suggest headphones.

## Limits for now

- **Co-hosts don't have powers yet.** They're marked in the room state, but only the host's device signs changes. Letting co-hosts approve on the host's behalf is the next step.
- **Listener counts are approximate.** Each relay reports how many listeners are below it every 10 seconds.
- **Echo cancellation on desktop:** not yet. Desktop speakers should use headphones.
- **No real phones yet.** Wi-Fi Direct group sizes vary by phone (often only a handful of direct connections), and real-world delay and battery use need testing on real devices.
