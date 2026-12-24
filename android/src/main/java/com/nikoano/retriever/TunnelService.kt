package com.nikoano.retriever

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.net.VpnService
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import org.json.JSONArray
import org.json.JSONObject
import java.net.InetSocketAddress

class TunnelService : VpnService() {
	companion object {
		const val START = "com.nikoano.retriever.START"
		const val STOP = "com.nikoano.retriever.STOP"
		private const val CHANNEL = "connection"
		private const val ID = 1
		private val worker = Handler(HandlerThread("retriever").apply { start() }.looper)
		@Volatile var state = State(R.string.offline)
			private set
	}

	data class State(val message: Int, val active: Boolean = false, val stats: JSONObject? = null,
		val mode: String? = null, val missingApps: Boolean = false)

	private val networks by lazy { getSystemService(ConnectivityManager::class.java) }
	private val notifications by lazy { getSystemService(NotificationManager::class.java) }
	private var tunnel: ParcelFileDescriptor? = null
	private var settings: String? = null
	private val available = mutableSetOf<Network>()
	private var watching = false
	private var running = false
	private var sessionId = 0
	private var mode: String? = null
	private var missingApps = false
	@Volatile private var selected = emptySet<String>()

	// Вызов из Rust. Неизвестный владелец не разрешает прямой выход.
	fun owner(protocol: Int, local: String, port: Int, remote: String, target: Int): Int {
		val uid = networks.getConnectionOwnerUid(protocol, InetSocketAddress(local, port), InetSocketAddress(remote, target))
		if (uid < 0) return -1
		val names = packageManager.getPackagesForUid(uid) ?: return -1
		return if (names.any { it in selected }) 1 else 0
	}

	private val changes = object : ConnectivityManager.NetworkCallback() {
		override fun onAvailable(value: Network) {
			if (!watching || value in available) return
			if (Build.VERSION.SDK_INT >= 31) available.clear()
			if (available.add(value)) restart()
		}

		override fun onLost(value: Network) {
			if (watching && available.remove(value)) restart()
		}
	}

	private fun notification(message: Int, warn: Boolean = false): Notification {
		val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
		val screen = Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
		val open = PendingIntent.getActivity(this, 0, screen, flags)
		val stop = PendingIntent.getService(this, 1, Intent(this, TunnelService::class.java).setAction(STOP), flags)
		val text = if (warn) getString(message) + " · " + getString(R.string.missing_apps) else getString(message)
		return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.retriever)
			.setContentTitle("Retriever").setContentText(text).setContentIntent(open)
			.addAction(Notification.Action.Builder(null, getString(R.string.disconnect), stop).build())
			.setOngoing(true).setOnlyAlertOnce(true).build()
	}

	override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
		if (intent?.action == STOP) {
			disconnect(startId)
			return START_NOT_STICKY
		}
		notifications.createNotificationChannel(NotificationChannel(CHANNEL, "Retriever", NotificationManager.IMPORTANCE_LOW))
		startForeground(ID, notification(R.string.connecting))
		state = State(R.string.connecting, true)
		worker.post {
			sessionId = startId
			try {
				closeSession()
				val profile = checkNotNull(Profiles.load(this).current)
				Native.connectionWarning(profile.getString("link"))?.let { return@post fail(it) }
				val vpn = profile.getBoolean("vpn") || (intent != null && intent.action != START) || isAlwaysOn
				if (vpn) {
					check(prepare(this) == null)
					selectApps(profile)
					tunnel = checkNotNull(Builder().setSession("Retriever").setMtu(1400)
						.addAddress("10.218.0.1", 32).addAddress("fd52:6574:7200::1", 128)
						.addDnsServer("10.218.0.2").addDnsServer("fd52:6574:7200::2")
						.addRoute("0.0.0.0", 0).addRoute("::", 0)
						.addDisallowedApplication(packageName).establish())
				}
				mode = if (vpn) profile.getString("mode") else "proxy"
				settings = profile.toString()
				// Даже при исключённом UID Android может вернуть наш TUN как сеть по умолчанию.
				val request = NetworkRequest.Builder()
					.addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
					.addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build()
				if (Build.VERSION.SDK_INT >= 31) networks.registerBestMatchingNetworkCallback(request, changes, worker)
				else networks.registerNetworkCallback(request, changes, worker)
				watching = true
				publish(R.string.waiting)
			} catch (_: Exception) {
				fail()
			}
		}
		// До establish() isAlwaysOn может вернуть false. При системном перезапуске
		// нужен исходный Intent, иначе профиль с прокси запустит неверный режим.
		return START_REDELIVER_INTENT
	}

	private fun selectApps(profile: JSONObject) {
		if (profile.getString("mode") == "all") return
		val apps = profile.getJSONArray("apps")
		selected = (0 until apps.length()).mapNotNull { i ->
			val name = apps.getString(i)
			try {
				packageManager.getApplicationInfo(name, 0)
				name
			} catch (_: PackageManager.NameNotFoundException) {
				null
			}
		}.toSet()
		missingApps = selected.size < apps.length()
		if (missingApps) {
			// Меняем только текущий сеанс. Пустой список включений не должен разрешать прямой выход.
			profile.put("apps", JSONArray(selected))
			if (selected.isEmpty() && profile.getString("targets").isBlank()) profile.put("mode", "all")
		}
	}

	private fun publish(message: Int, stats: JSONObject? = null) {
		val changed = state.message != message
		state = State(message, true, stats, mode, missingApps)
		if (changed) notifications.notify(ID, notification(message, missingApps))
	}

	private fun restart() {
		worker.removeCallbacks(tick)
		publish(R.string.connecting)
		stopNative()
		worker.postDelayed(tick, 300)
	}

	private val tick = object : Runnable {
		override fun run() {
			val config = settings ?: return
			try {
				if (available.isEmpty()) {
					publish(R.string.waiting)
					return
				}
				if (!running) {
					running = Native.call("start", config, tunnel?.fd ?: -1, this@TunnelService) != null
					if (!running && tunnel == null) return fail()
				}
				val stats = if (running) Native.call("stats") else null
				if (stats == null) {
					stopNative()
					publish(R.string.retrying)
				} else {
					publish(if (tunnel != null) R.string.vpn_on else R.string.proxy_on, JSONObject(stats))
				}
				worker.postDelayed(this, if (running) 3000 else 10000)
			} catch (_: Exception) {
				fail()
			}
		}
	}

	private fun stopNative() {
		if (running) Native.call("stop")
		running = false
	}

	private fun closeSession() {
		worker.removeCallbacks(tick)
		if (watching) networks.unregisterNetworkCallback(changes)
		watching = false
		available.clear()
		settings = null
		stopNative()
		mode = null
		missingApps = false
		selected = emptySet()
		tunnel?.close()
		tunnel = null
	}

	private fun fail(message: Int = R.string.start_error) {
		closeSession()
		if (stopSelfResult(sessionId)) state = State(message)
	}

	// Android держит привязку к VpnService, пока открыт TUN.
	private fun disconnect(startId: Int? = null) {
		worker.post {
			closeSession()
			if (stopSelfResult(startId ?: sessionId)) {
				stopForeground(STOP_FOREGROUND_REMOVE)
				state = State(R.string.offline)
			}
		}
	}

	override fun onRevoke() { disconnect() }

	override fun onDestroy() {
		worker.post {
			if (settings != null) {
				closeSession()
				state = State(R.string.offline)
			}
		}
		super.onDestroy()
	}
}
