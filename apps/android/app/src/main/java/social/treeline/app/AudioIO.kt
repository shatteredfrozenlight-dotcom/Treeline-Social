package social.treeline.app

import android.Manifest
import android.annotation.SuppressLint
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import androidx.core.content.ContextCompat
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject

/** A voice clip playing now. */
data class ClipState(val hash: String, val posMs: Long, val durMs: Long)

/**
 * The phone's microphone and speaker, plugged into the engine. The engine
 * decides when the mic is needed (recording a voice note, or your turn in a
 * Space); this just moves 48 kHz mono 16-bit sound in and out.
 */
class AudioIO(private val app: TreelineApp) {
    @Volatile private var recording = false
    @Volatile private var speaking = false
    @Volatile private var clipToken = 0
    val clip = MutableStateFlow<ClipState?>(null)

    fun hasMic(): Boolean =
        ContextCompat.checkSelfPermission(app, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** Called a few times a second: starts or stops the mic and the live speaker. */
    fun sync() {
        val engine = app.engine
        val wanted = try { engine.micWanted() } catch (e: Exception) { false }
        if (wanted && !recording && hasMic()) startMic()
        if (!wanted && recording) recording = false
        val inSpace = try { JSONObject(engine.spaceView()).optBoolean("in_space") } catch (e: Exception) { false }
        if (inSpace && !speaking) startSpeaker()
        if (!inSpace && speaking) speaking = false
    }

    @SuppressLint("MissingPermission")
    private fun startMic() {
        recording = true
        Thread({
            val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
            val rec = try {
                // VOICE_COMMUNICATION turns on the phone's echo cancelling.
                AudioRecord(
                    MediaRecorder.AudioSource.VOICE_COMMUNICATION, RATE,
                    AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, FRAME * 2 * 8),
                )
            } catch (e: Exception) {
                app.toasts.tryEmit("Can't use the microphone.")
                recording = false
                return@Thread
            }
            if (rec.state != AudioRecord.STATE_INITIALIZED) {
                app.toasts.tryEmit("Can't use the microphone.")
                rec.release()
                recording = false
                return@Thread
            }
            val buf = ShortArray(FRAME)
            rec.startRecording()
            while (recording) {
                val n = rec.read(buf, 0, buf.size)
                if (n > 0) {
                    try { app.engine.pushMic(toBytes(buf, n)) } catch (_: Exception) {}
                }
            }
            rec.stop()
            rec.release()
        }, "treeline-mic").start()
    }

    private fun track(): AudioTrack {
        val min = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT)
        return AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build(),
            )
            .setAudioFormat(
                AudioFormat.Builder()
                    .setSampleRate(RATE)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .build(),
            )
            .setBufferSizeInBytes(maxOf(min, FRAME * 2 * 6))
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
    }

    /** Plays whoever has the floor in the Space you're in. */
    private fun startSpeaker() {
        speaking = true
        Thread({
            val t = track()
            t.play()
            while (speaking) {
                val b = try { app.engine.takeSpeaker((FRAME * 2).toUInt()) } catch (e: Exception) { ByteArray(0) }
                if (b.isEmpty()) {
                    Thread.sleep(10)
                } else {
                    t.write(b, 0, b.size)
                }
            }
            t.stop()
            t.release()
        }, "treeline-speaker").start()
    }

    /** Plays a voice clip from a post. */
    fun playClip(hash: String) {
        val token = ++clipToken
        Thread({
            val pcm = try { app.engine.clipPcm(hash) } catch (e: Exception) {
                app.toasts.tryEmit(e.message ?: "Can't play that clip.")
                return@Thread
            }
            val durMs = pcm.size / 2 * 1000L / RATE
            clip.value = ClipState(hash, 0, durMs)
            val t = track()
            t.play()
            var off = 0
            val chunk = FRAME * 2 * 10
            while (off < pcm.size && token == clipToken) {
                val n = minOf(chunk, pcm.size - off)
                t.write(pcm, off, n)
                off += n
                clip.value = ClipState(hash, minOf(durMs, t.playbackHeadPosition * 1000L / RATE), durMs)
            }
            if (token == clipToken) {
                // Let the tail finish.
                while (t.playbackHeadPosition < pcm.size / 2 && token == clipToken) {
                    clip.value = ClipState(hash, t.playbackHeadPosition * 1000L / RATE, durMs)
                    Thread.sleep(100)
                }
            }
            t.stop()
            t.release()
            if (token == clipToken) clip.value = null
        }, "treeline-clip").start()
    }

    fun stopClip() {
        clipToken++
        clip.value = null
    }

    companion object {
        const val RATE = 48_000
        const val FRAME = 960

        fun toBytes(s: ShortArray, n: Int): ByteArray {
            val out = ByteArray(n * 2)
            for (i in 0 until n) {
                val v = s[i].toInt()
                out[i * 2] = (v and 0xff).toByte()
                out[i * 2 + 1] = ((v shr 8) and 0xff).toByte()
            }
            return out
        }
    }
}
