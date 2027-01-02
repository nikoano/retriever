package com.nikoano.retriever

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.text.InputType
import android.text.format.Formatter
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.*
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import java.io.File
import java.util.UUID
import androidx.core.view.WindowInsetsCompat
import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.journeyapps.barcodescanner.ScanOptions
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

class MainActivity : Activity() {
	private val work = Executors.newSingleThreadExecutor()
	private lateinit var profiles: Profiles
	private lateinit var page: LinearLayout
	private lateinit var status: TextView
	private lateinit var modeLabel: TextView
	private lateinit var proxyHint: TextView
	private lateinit var vpnSettings: Button
	private lateinit var totals: TextView
	private lateinit var connect: Button
	private var connectionWarning: Int? = null
	private val checks by lazy { getSharedPreferences("updateChecks", MODE_PRIVATE) }
	private var checking = false
	private var updatesButton: Button? = null
	private val editors = mutableListOf<View>()
	private val mint = Color.rgb(75, 216, 198)
	private val amber = Color.rgb(255, 195, 106)
	private val muted = Color.rgb(178, 191, 212)
	private val ink = Color.rgb(16, 21, 35)
	private val panel = Color.rgb(30, 40, 61)
	private val modes = listOf("all", "include", "exclude")
	private val modeNames = listOf(R.string.all, R.string.include, R.string.exclude)
	private val refresh = object : Runnable {
		override fun run() {
			update()
			if (::profiles.isInitialized && profiles.updates.optBoolean("enabled", true) &&
				System.currentTimeMillis() - checks.getLong("last", 0) >= 86_400_000L &&
				!TunnelService.state.active && !checking) checkUpdates(false)
			page.postDelayed(this, 1000)
		}
	}

	private fun dp(size: Int) = (resources.displayMetrics.density * size).toInt()
	private fun box(color: Int, radius: Int = 16) = GradientDrawable().apply {
		setColor(color)
		cornerRadius = dp(radius).toFloat()
	}

	private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }

	private fun <T : View> LinearLayout.place(child: T, top: Int = 8): T {
		addView(child, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(top) })
		return child
	}

	private fun LinearLayout.label(value: String, size: Int = 15, color: Int = muted) =
		place(TextView(this@MainActivity).apply {
			text = value
			textSize = size.toFloat()
			setTextColor(color)
			if (size >= 20) setTypeface(typeface, Typeface.BOLD)
		})

	private fun LinearLayout.button(title: Int, primary: Boolean = false, action: () -> Unit): Button =
		place(Button(this@MainActivity).apply {
			setText(title)
			isAllCaps = false
			textSize = 16f
			minHeight = dp(50)
			setPadding(dp(12), dp(10), dp(12), dp(10))
			setTextColor(if (primary) ink else Color.WHITE)
			background = box(if (primary) mint else panel)
			setOnClickListener { action() }
		}, 12)

	private fun LinearLayout.edit(title: Int, action: () -> Unit) {
		editors.add(button(title, action = action))
	}

	private fun LinearLayout.input(value: String, hint: String, secret: Boolean = false): EditText =
		place(EditText(this@MainActivity).apply {
			this.hint = hint
			setText(value)
			textSize = 16f
			isSaveEnabled = false
			importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
			inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
				if (secret) InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD else InputType.TYPE_TEXT_FLAG_MULTI_LINE
		})

	override fun onCreate(savedInstanceState: Bundle?) {
		super.onCreate(savedInstanceState)
		window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
		page = column().apply { setPadding(dp(22), dp(16), dp(22), dp(32)) }
		val scroll = ScrollView(this).apply {
			addView(page)
			ViewCompat.setOnApplyWindowInsetsListener(this) { view, insets ->
				val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
				view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
				insets
			}
		}
		setContentView(scroll)
		load()
	}

	private fun load() {
		try {
			profiles = Profiles.load(this)
			draw()
		} catch (_: Exception) {
			page.removeAllViews()
			page.label(getString(R.string.store_error))
		}
	}

	private fun save(change: () -> Unit): Boolean {
		if (TunnelService.state.active) {
			toast(R.string.stop_first)
			return false
		}
		try {
			change()
			profiles.save(this)
			draw()
		} catch (_: Exception) {
			toast(R.string.store_error)
			load()
		}
		return true
	}

	override fun onResume() {
		super.onResume()
		if (::profiles.isInitialized && profiles.stale) return recreate()
		refresh.run()
	}

	override fun onPause() {
		page.removeCallbacks(refresh)
		super.onPause()
	}

	override fun onDestroy() {
		work.shutdownNow()
		super.onDestroy()
	}

	private fun draw() {
		editors.clear()
		page.removeAllViews()
		page.label("Retriever", 27, Color.WHITE).apply {
			setCompoundDrawablesWithIntrinsicBounds(R.drawable.retriever, 0, 0, 0)
			compoundDrawablePadding = dp(10)
			gravity = Gravity.CENTER_VERTICAL
		}
		val card = page.place(column(), 22).apply {
			background = box(panel, 22)
			setPadding(dp(18), dp(12), dp(18), dp(18))
		}
		val profile = profiles.current
		if (profile == null) {
			card.label(getString(R.string.empty), 18, Color.WHITE)
			page.button(R.string.add, true) { add() }
			addUpdates()
			return
		}
		status = card.label("", 22)
		card.label(profile.optString("name", profile.getString("label")), 18, Color.WHITE)
		if (profile.has("name")) card.label(profile.getString("label"))
		val link = profile.getString("link")
		connectionWarning = Native.connectionWarning(link)
		connectionWarning?.let { card.label(getString(it), 15, amber) }
		modeLabel = card.label("")
		totals = card.label("", 14)
		connect = card.button(R.string.connect, true) {
			if (TunnelService.state.active) startService(Intent(this, TunnelService::class.java).setAction(TunnelService.STOP))
			else requestConnection()
		}
		proxyHint = page.label(getString(R.string.proxy_hint), 14)
		if (profiles.items.length() > 1) page.edit(R.string.profiles) { chooseProfile() }
		page.edit(R.string.settings) { settings(profile) }
		page.edit(R.string.add) { add() }
		page.button(R.string.doctor) {
			toast(R.string.testing)
			work.execute {
				val ok = Native.call("doctor", link) != null
				runOnUiThread { toast(if (ok) R.string.passed else R.string.failed) }
			}
		}.apply {
			isEnabled = connectionWarning == null
			if (!isEnabled) alpha = 0.45f
		}
		vpnSettings = page.button(R.string.always_on) { startActivity(Intent(Settings.ACTION_VPN_SETTINGS)) }
		page.edit(R.string.delete) {
			AlertDialog.Builder(this).setTitle(R.string.delete).setMessage(profile.getString("label"))
				.setNegativeButton(android.R.string.cancel, null)
				.setPositiveButton(R.string.delete) { _, _ ->
					save {
						profiles.items.remove(profiles.index)
						profiles.index = 0
					}
				}.show()
		}
		addUpdates()
		update()
	}

	private fun addUpdates() {
		updatesButton = page.button(R.string.updates) { updateSettings() }
		showUpdate()
	}

	private fun showUpdate() {
		val version = if (checks.getString("installed", null) == installed()) checks.getString("available", "") else ""
		updatesButton?.apply {
			isEnabled = !checking
			text = when {
				checking -> getString(R.string.update_wait)
				!version.isNullOrEmpty() -> getString(R.string.update_available, version)
				else -> getString(R.string.updates)
			}
		}
	}

	private fun installed() = packageManager.getPackageInfo(packageName, 0).versionName.orEmpty()

	private fun updateSettings() {
		val form = column()
		val options = profiles.updates
		form.label("Retriever " + installed(), 18, Color.WHITE)
		val auto = form.place(Switch(this)).apply {
			setText(R.string.update_daily)
			isChecked = options.optBoolean("enabled", true)
			minHeight = dp(48)
		}
		val routes = listOf("auto", "upstreams", "direct")
		val transport = form.place(Spinner(this)).apply {
			adapter = ArrayAdapter(this@MainActivity, android.R.layout.simple_spinner_dropdown_item,
				listOf(R.string.update_auto, R.string.update_profile, R.string.update_direct).map { getString(it) })
			setSelection(routes.indexOf(options.optString("transport", "auto")))
		}
		form.label(getString(R.string.update_hint), 13)
		form.label(getString(R.string.update_mirror))
		val mirror = form.input(options.optString("mirror"), "https://mirror.example.org").apply { setSingleLine() }
		val auth = options.optJSONObject("auth")
		val user = form.input(auth?.optString("username").orEmpty(), getString(R.string.update_user)).apply { setSingleLine() }
		val password = form.input(auth?.optString("password").orEmpty(), getString(R.string.update_password), true)
		form.button(R.string.update_check) { checkUpdates(true) }
		form.label(getString(R.string.update_saved), 13)
		dialog(R.string.updates, form, R.string.save) {
			val url = mirror.text.toString().trim()
			val name = user.text.toString().trim()
			val pass = password.text.toString()
			val route = routes[transport.selectedItemPosition]
			val uri = Uri.parse(url)
			if ((route == "upstreams" && profiles.current == null) ||
				(url.isNotEmpty() && (uri.scheme != "https" || uri.host.isNullOrEmpty() ||
					uri.userInfo != null || uri.query != null || uri.fragment != null)) ||
				(name.isEmpty() != pass.isEmpty()) || (name.isNotEmpty() && (url.isEmpty() || ':' in name))) {
				toast(R.string.update_settings_error)
				false
			} else save {
				val next = JSONObject().put("enabled", auto.isChecked).put("transport", route)
				if (url.isNotEmpty()) next.put("mirror", url)
				if (name.isNotEmpty()) next.put("auth", JSONObject().put("username", name).put("password", pass))
				profiles.updates = next
				checks.edit().clear().apply()
			}
		}
	}

	private fun updateQuery() = JSONObject().put("options", profiles.updates)
		.put("link", profiles.current?.getString("link").orEmpty()).toString()

	private fun checkUpdates(manual: Boolean) {
		if (checking) return
		if (TunnelService.state.active) return toast(R.string.update_disconnect)
		val query = updateQuery()
		checking = true
		checks.edit().putLong("last", System.currentTimeMillis()).apply()
		showUpdate()
		if (manual) toast(R.string.update_wait)
		work.execute {
			val version = Native.call("updates", query)
			runOnUiThread {
				if (isDestroyed || isFinishing) return@runOnUiThread
				checking = false
				if (profiles.stale || query != updateQuery()) {
					showUpdate()
					return@runOnUiThread
				}
				if (version != null) checks.edit().putString("available", version).putString("installed", installed()).apply()
				showUpdate()
				if (!manual) return@runOnUiThread
				if (version == null) return@runOnUiThread toast(R.string.update_error)
				if (version.isEmpty()) return@runOnUiThread toast(R.string.update_current)
				AlertDialog.Builder(this).setTitle(getString(R.string.update_available, version))
					.setMessage(getString(R.string.update_prompt, installed(), version))
					.setNegativeButton(android.R.string.cancel, null)
					.setPositiveButton(R.string.update_install) { _, _ -> download(query, version) }.show()
			}
		}
	}

	private fun download(query: String, version: String) {
		if (checking) return
		if (TunnelService.state.active) return toast(R.string.update_disconnect)
		if (!packageManager.canRequestPackageInstalls()) {
			toast(R.string.update_permission)
			runCatching { startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName"))) }
				.onFailure { toast(R.string.update_error) }
			return
		}
		checking = true
		showUpdate()
		toast(R.string.update_wait)
		work.execute {
			val folder = File(cacheDir, "updates")
			folder.mkdirs()
			folder.listFiles()?.filter { it.lastModified() < System.currentTimeMillis() - 86_400_000L }?.forEach { it.delete() }
			val apk = File(folder, UUID.randomUUID().toString() + ".apk")
			val request = JSONObject(query).put("version", version).put("path", apk.absolutePath)
			val downloaded = Native.call("updates", request.toString()) == version
			val ready = downloaded && runCatching {
				val flags = PackageManager.GET_SIGNING_CERTIFICATES
				val current = packageManager.getPackageInfo(packageName, flags)
				val next = checkNotNull(packageManager.getPackageArchiveInfo(apk.absolutePath, flags))
				next.packageName == packageName && next.versionName == version && next.longVersionCode > current.longVersionCode &&
					checkNotNull(next.signingInfo).apkContentsSigners.toSet().let {
						it.isNotEmpty() && it == checkNotNull(current.signingInfo).apkContentsSigners.toSet()
					}
			}.getOrDefault(false)
			runOnUiThread {
				checking = false
				if (!ready || isDestroyed || isFinishing || TunnelService.state.active || profiles.stale || query != updateQuery()) {
					apk.delete()
					if (!isDestroyed) toast(if (downloaded) R.string.update_rejected else R.string.update_download_error)
				} else runCatching {
					val uri = FileProvider.getUriForFile(this, "$packageName.updates", apk)
					startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
						.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
				}.onFailure { toast(R.string.update_error) }
				showUpdate()
			}
		}
	}

	private fun update() {
		if (!::status.isInitialized || !::profiles.isInitialized) return
		val profile = profiles.current ?: return
		val state = TunnelService.state
		val mode = state.mode ?: if (profile.getBoolean("vpn")) profile.getString("mode") else "proxy"
		val vpn = mode != "proxy"
		val label = getString(if (vpn) modeNames[modes.indexOf(mode)] else R.string.proxy)
		modeLabel.text = if (state.missingApps) label + "\n" + getString(R.string.missing_apps) else label
		proxyHint.visibility = if (vpn || connectionWarning != null) View.GONE else View.VISIBLE
		vpnSettings.visibility = if (vpn && connectionWarning == null) View.VISIBLE else View.GONE
		status.setText(state.message)
		status.setTextColor(if (state.stats != null) mint else amber)
		connect.isEnabled = state.active || connectionWarning == null
		connect.alpha = if (connect.isEnabled) 1f else 0.45f
		connect.setText(if (state.active) R.string.disconnect else R.string.connect)
		editors.forEach { it.isEnabled = !state.active; it.alpha = if (state.active) 0.45f else 1f }
		totals.text = state.stats?.let {
			val rx = Formatter.formatShortFileSize(this, it.getLong("rx"))
			val tx = Formatter.formatShortFileSize(this, it.getLong("tx"))
			getString(R.string.traffic) + "   ↓ $rx   ↑ $tx\n" + getString(R.string.errors) + "  " + it.getLong("errors")
		} ?: ""
		totals.visibility = if (state.stats == null) View.GONE else View.VISIBLE
	}

	private fun requestConnection() {
		if (!::profiles.isInitialized || profiles.stale || TunnelService.state.active || connectionWarning != null) return
		val vpn = profiles.current?.getBoolean("vpn") ?: return
		if (vpn) VpnService.prepare(this)?.let { startActivityForResult(it, VPN); return }
		if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
			requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFY)
		} else start()
	}

	private fun start() {
		if (!::profiles.isInitialized || profiles.stale || TunnelService.state.active || connectionWarning != null) return
		startForegroundService(Intent(this, TunnelService::class.java).setAction(TunnelService.START))
	}

	override fun onRequestPermissionsResult(code: Int, permissions: Array<out String>, results: IntArray) {
		super.onRequestPermissionsResult(code, permissions, results)
		if (code == NOTIFY) start()
	}

	private fun chooseProfile() {
		val names = Array(profiles.items.length()) {
			val item = profiles.items.getJSONObject(it)
			item.optString("name", item.getString("label"))
		}
		AlertDialog.Builder(this).setTitle(R.string.profiles).setSingleChoiceItems(names, profiles.index) { d, i ->
			save { profiles.index = i }
			d.dismiss()
		}.show()
	}

	private fun dialog(title: Int, body: LinearLayout, positive: Int, action: () -> Boolean) {
		body.setPadding(dp(20), 0, dp(20), dp(10))
		val dialog = AlertDialog.Builder(this).setTitle(title).setView(ScrollView(this).apply { addView(body) })
			.setNegativeButton(android.R.string.cancel, null).setPositiveButton(positive, null).create()
		dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
		dialog.show()
		dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener { if (action()) dialog.dismiss() }
	}

	private fun settings(profile: JSONObject) {
		val form = column()
		val name = form.input(profile.optString("name"), getString(R.string.name)).apply { setSingleLine() }
		val link = profile.getString("link")
		connectionWarning?.let { form.label(getString(it), 15, amber) }
		val currentMeeting = Native.call("meetingLink", link)
		val meeting = currentMeeting?.let {
			form.label(profile.getString("label"))
			form.label(getString(R.string.meeting_link), 16, Color.WHITE)
			val field = form.input(it, "https://…", true)
			form.label(getString(R.string.meeting_hint), 14)
			field
		}
		val vpn = form.place(Switch(this)).apply {
			setText(R.string.vpn)
			isChecked = profile.getBoolean("vpn")
			minHeight = dp(48)
		}
		val proxy = form.label(getString(R.string.proxy) + "\n" + getString(R.string.proxy_hint))
		val split = form.place(column())
		split.label(getString(R.string.split))
		val mode = split.place(Spinner(this)).apply {
			adapter = ArrayAdapter(this@MainActivity, android.R.layout.simple_spinner_dropdown_item, modeNames.map { getString(it) })
			setSelection(modes.indexOf(profile.getString("mode")))
		}
		val rules = split.place(column())
		val targets = rules.input(profile.getString("targets"), getString(R.string.targets))
		val apps = profile.getJSONArray("apps")
		val selected = (0 until apps.length()).map { apps.getString(it) }.toMutableSet()
		val choose = rules.button(R.string.apps) {}
		choose.setOnClickListener { pickApps(selected, choose) }
		choose.text = getString(R.string.apps_count, selected.size)
		mode.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
			override fun onItemSelected(parent: AdapterView<*>, view: View?, i: Int, id: Long) {
				rules.visibility = if (i == 0) View.GONE else View.VISIBLE
			}
			override fun onNothingSelected(parent: AdapterView<*>) {}
		}
		fun display() {
			split.visibility = if (vpn.isChecked) View.VISIBLE else View.GONE
			proxy.visibility = if (vpn.isChecked) View.GONE else View.VISIBLE
		}
		display()
		vpn.setOnCheckedChangeListener { _, _ -> display() }
		form.label(getString(R.string.hub))
		val hub = form.input(profile.getString("hub"), "https://hub.example.org").apply { setSingleLine() }
		val token = form.input(profile.getString("token"), getString(R.string.token), true)
		dialog(R.string.settings, form, R.string.save) {
			val copy = JSONObject(profile.toString()).put("vpn", vpn.isChecked)
				.put("hub", hub.text.toString().trim()).put("token", token.text.toString().trim())
			if (vpn.isChecked) {
				copy.put("mode", modes[mode.selectedItemPosition]).put("targets", targets.text.toString())
					.put("apps", JSONArray(selected))
			}
			val label = name.text.toString().trim()
			if (label.isBlank()) copy.remove("name") else copy.put("name", label)
			if (meeting != null && meeting.text.toString() != currentMeeting) {
				val request = JSONArray().put(link).put(meeting.text.toString())
				val updated = Native.call("withMeetingLink", request.toString())
				if (updated == null) {
					toast(R.string.meeting_error)
					return@dialog false
				}
				val connection = JSONObject(updated)
				copy.put("label", connection.getString("label")).put("link", connection.getString("link"))
			}
			if (Native.call("check", copy.toString()) == null) {
				toast(R.string.settings_error)
				false
			} else save { profiles.items.put(profiles.index, copy) }
		}
	}

	private fun pickApps(selected: MutableSet<String>, choose: Button) {
		val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
		val apps = packageManager.queryIntentActivities(intent, 0).associate {
			it.activityInfo.packageName to it.loadLabel(packageManager).toString()
		}
		val packages = (apps.keys + selected - packageName).sortedBy { apps[it] ?: it }
		val names = packages.map { (apps[it] ?: "") + "\n" + it }.toTypedArray()
		val checks = BooleanArray(packages.size) { packages[it] in selected }
		AlertDialog.Builder(this).setTitle(R.string.apps)
			.setMultiChoiceItems(names, checks) { _, i, checked -> checks[i] = checked }
			.setNegativeButton(android.R.string.cancel, null)
			.setPositiveButton(android.R.string.ok) { _, _ ->
				selected.clear()
				packages.filterIndexedTo(selected) { i, _ -> checks[i] }
				choose.text = getString(R.string.apps_count, selected.size)
			}.show()
	}

	private fun add() {
		AlertDialog.Builder(this).setTitle(R.string.add)
			.setItems(arrayOf(getString(R.string.scan), getString(R.string.import_text), getString(R.string.import_file))) { _, choice ->
				when (choice) {
					0 -> startActivityForResult(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
						.setBeepEnabled(false).createScanIntent(this), SCAN)
					1 -> {
						val form = column()
						val text = form.input("", "retriever://…", true).apply {
							inputType = inputType or InputType.TYPE_TEXT_FLAG_MULTI_LINE
							maxLines = 6
						}
						dialog(R.string.import_text, form, R.string.preview) {
							val value = text.text.toString()
							import { value }
							true
						}
					}
					2 -> startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
						addCategory(Intent.CATEGORY_OPENABLE)
						type = "*/*"
					}, FILE)
				}
			}.show()
	}

	override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
		super.onActivityResult(requestCode, resultCode, data)
		if (resultCode != RESULT_OK) return
		when (requestCode) {
			VPN -> requestConnection()
			SCAN -> import { checkNotNull(data?.getStringExtra("SCAN_RESULT")) }
			FILE -> data?.data?.let { uri ->
				import {
					val bytes = checkNotNull(contentResolver.openInputStream(uri)).use { input ->
						val out = java.io.ByteArrayOutputStream()
						val buffer = ByteArray(16384)
						while (true) {
							val n = input.read(buffer)
							if (n < 0) break
							check(out.size() + n <= 4 * 1024 * 1024)
							out.write(buffer, 0, n)
						}
						out.toByteArray()
					}
					decode(bytes)
				}
			}
		}
	}

	private fun decode(bytes: ByteArray): String {
		val meta = BitmapFactory.Options().apply { inJustDecodeBounds = true }
		BitmapFactory.decodeByteArray(bytes, 0, bytes.size, meta)
		if (meta.outWidth <= 0) return bytes.toString(Charsets.UTF_8)
		while (maxOf(meta.outWidth, meta.outHeight) / meta.inSampleSize.coerceAtLeast(1) > 2048) {
			meta.inSampleSize = meta.inSampleSize.coerceAtLeast(1) * 2
		}
		meta.inJustDecodeBounds = false
		val bitmap = checkNotNull(BitmapFactory.decodeByteArray(bytes, 0, bytes.size, meta))
		val pixels = IntArray(bitmap.width * bitmap.height)
		bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
		val source = RGBLuminanceSource(bitmap.width, bitmap.height, pixels)
		return QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source))).text
	}

	private fun import(source: () -> String) {
		work.execute {
			val items = runCatching { JSONArray(checkNotNull(Native.call("import", source()))) }.getOrNull()
			runOnUiThread {
				if (isFinishing || isDestroyed) return@runOnUiThread
				if (items == null) return@runOnUiThread toast(R.string.invalid)
				val names = Array(items.length()) { items.getJSONObject(it).getString("label") }
				fun confirm(i: Int) {
					val item = items.getJSONObject(i)
					val warning = Native.connectionWarning(item.getString("link"))?.let { getString(it) }
					AlertDialog.Builder(this).setTitle(R.string.confirm)
						.setMessage(listOfNotNull(names[i], warning, getString(R.string.trust)).joinToString("\n\n"))
						.setNegativeButton(android.R.string.cancel, null)
						.setPositiveButton(R.string.save) { _, _ ->
							save { profiles.add(item) }
						}.show()
				}
				if (items.length() == 1) confirm(0)
				else AlertDialog.Builder(this).setTitle(R.string.choose).setItems(names) { _, i -> confirm(i) }.show()
			}
		}
	}

	private fun toast(message: Int) {
		Toast.makeText(this, message, Toast.LENGTH_LONG).show()
	}

	private companion object {
		const val VPN = 1
		const val NOTIFY = 2
		const val SCAN = 3
		const val FILE = 4
	}
}
