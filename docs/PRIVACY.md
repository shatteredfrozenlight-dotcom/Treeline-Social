# What Treeline keeps private

## Public timeline: public by design

Posts, articles and voice posts are signed and readable by anyone in range. That's the point of them. The signature proves who wrote them and that nothing was changed.

## DMs and group chats: members only

| Who | Can read messages | Knows who's talking | Knows a conversation exists |
|---|---|---|---|
| The people in the conversation | Yes | Yes | Yes |
| Phones that relay the messages | No | No | No, only that *some* sealed mail passed through |
| Someone listening on the same Wi-Fi or Bluetooth | No | No | No |
| A contact who isn't in the group | No | No | No |
| Someone removed from a group | Nothing sent after removal | Not after removal | No: the group's envelopes change |

Two layers of encryption protect every private message.

1. **End-to-end encryption, from vodozemac 0.10 (Matrix's audited Rust library):**
   - **DMs** use Olm, a Double Ratchet. Every message has its own key, so stealing today's key doesn't unlock yesterday's messages. A conversation also heals after a compromise once both sides have sent new messages.
   - **Groups** use Megolm. Each member has a sender key that only the other members get, delivered privately over each pair's Olm channel. Sender keys are replaced every 100 messages or 7 days, and whenever someone joins or leaves.
   - **Who's who:** chat keys are signed with your Treeline identity, so nobody can slip in their own keys. In-person verification (QR plus check-words) covers the rest.
2. **Sealed envelopes, the metadata layer:**
   - Every message is wrapped in an envelope encrypted to the recipient (HPKE, RFC 9180) or to the group's current key. From outside, every envelope looks the same: random-looking bytes padded to one of six standard sizes. There's no sender, recipient, group id or real length.
   - Relays store and pass envelopes for up to 7 days, so mail reaches people who were out of range. Each one needs a little proof-of-work, and each neighbour is rate-limited, because relays can't see senders to limit them.
   - Recipients find their mail by trying to open each envelope, which is cheap.

## Rules

- **AI members:** AI (machine) keys can't send or receive DMs. They can be in a group only if its admin allowed AI members, and their messages always carry the AI badge.
- **Group invites:** only people you've added as contacts can add you to a group. Other invites are ignored.
- **Membership changes:** only the group's admin can change members. Every change is signed and numbered, so it can't be replayed or rolled back.
- **Replays:**
  - A copied message is ignored.
  - An expired envelope is never opened.
  - A recorded first message can't be replayed later, because every first-contact key exchange is remembered.
- **Weak keys:** weak encryption keys are rejected everywhere. That's the class of issue publicly reported in vodozemac in February 2026 and fixed in 0.10.0. Treeline checks its own keys too.

## Honest limits

- **Delivery receipts reveal timing.** A neighbour who sees mail arrive at your phone and a new envelope leave right after could guess you got something. Receipts can be turned off (`send_receipts`).
- **Being near someone isn't anonymous.** Bluetooth and Wi-Fi radios are visible to anyone close by. Sealing hides *what* and *who you're talking to*, not that your device is present.
- **Removed members aren't told.** They simply stop receiving. A signed "you were removed" notice is planned.
- **Megolm has a known trade-off.** Within one sender key, a member who learns it can read that sender's later messages until the next rotation. Rotation on every membership change, plus every 100 messages or 7 days, keeps that window small.
- **First contact relies on a reusable prekey.** The prekey is rotated weekly, so first contact works offline, but the first message has weaker forward secrecy than later ones until the other person replies. Signal's design has the same property.
- **Inner MACs are truncated.** Olm "version 1" uses 8-byte message tags, as Matrix and Signal do. Every message is also inside a full-strength ChaCha20-Poly1305 envelope.
- **Nothing is saved to disk yet.** Keeping keys, sessions and history across restarts, encrypted at rest, is the storage build.
- **This needs an independent security review** before real people rely on it. Self-testing isn't a substitute.
