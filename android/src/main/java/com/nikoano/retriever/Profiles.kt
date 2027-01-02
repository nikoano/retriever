package com.nikoano.retriever

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

object Native {
	init { System.loadLibrary("retriever_android") }

	external fun call(action: String, payload: String = "", fd: Int = -1, service: TunnelService? = null): String?

	fun connectionWarning(link: String): Int? = when (call("connectionAvailable", link)) {
		"true" -> null
		"false" -> R.string.meeting_unavailable
		else -> R.string.profile_unavailable
	}
}

class Profiles(private val data: JSONObject) {
	private var revision = latestRevision
	val stale: Boolean get() = revision != latestRevision
	var updates: JSONObject
		get() = data.optJSONObject("updates") ?: JSONObject()
		set(value) { data.put("updates", value) }
	val items: JSONArray = data.getJSONArray("profiles")
	var index: Int
		get() = data.optInt("selected", 0)
		set(value) { data.put("selected", value) }
	val current: JSONObject? get() = items.optJSONObject(index)

	fun add(connection: JSONObject) {
		items.put(connection.put("vpn", true).put("mode", "all").put("targets", "")
			.put("apps", JSONArray()).put("hub", "").put("token", ""))
		index = items.length() - 1
	}

	fun save(context: Context) = synchronized(Profiles::class.java) {
		check(!stale)
		val cipher = Cipher.getInstance(ALGORITHM)
		cipher.init(Cipher.ENCRYPT_MODE, key(true))
		val encrypted = cipher.doFinal(data.toString().toByteArray())
		val file = file(context)
		val stream = file.startWrite()
		try {
			stream.write(cipher.iv)
			stream.write(encrypted)
			file.finishWrite(stream)
			revision = ++latestRevision
		} catch (e: Exception) {
			file.failWrite(stream)
			throw e
		}
	}

	companion object {
		@Volatile private var latestRevision = 0L
		private const val ALIAS = "retriever.profiles.v1"
		private const val ALGORITHM = "AES/GCM/NoPadding"

		private fun file(context: Context) = AtomicFile(File(context.noBackupFilesDir, "profiles.v1"))

		private fun key(create: Boolean): SecretKey {
			val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
			(store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
			check(create)
			val generator = KeyGenerator.getInstance("AES", "AndroidKeyStore")
			generator.init(KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
				.setBlockModes(KeyProperties.BLOCK_MODE_GCM)
				.setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
				.setKeySize(256).build())
			return generator.generateKey()
		}

		fun load(context: Context): Profiles = synchronized(Profiles::class.java) {
			val file = file(context)
			// После прерванной записи Android 10 восстанавливает резервную копию при чтении.
			val bytes = try {
				file.readFully()
			} catch (e: FileNotFoundException) {
				if (file.baseFile.exists()) throw e
				return Profiles(JSONObject().put("profiles", JSONArray()))
			}
			val cipher = Cipher.getInstance(ALGORITHM)
			cipher.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, bytes, 0, 12))
			Profiles(JSONObject(String(cipher.doFinal(bytes, 12, bytes.size - 12), Charsets.UTF_8)))
		}
	}
}
