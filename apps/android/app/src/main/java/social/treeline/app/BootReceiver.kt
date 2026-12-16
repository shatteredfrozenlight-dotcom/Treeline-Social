package social.treeline.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * After the phone restarts (or Treeline is updated), wakes the app so it
 * goes back on the mesh and carries on passing along what it saved, unless
 * the person took it off the mesh. Starting the app's process is enough:
 * TreelineApp.onCreate loads what was saved and starts the mesh service.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> {
                (context.applicationContext as? TreelineApp)?.startMesh()
            }
        }
    }
}
