package app.piccove.android.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONArray
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

data class SavedSession(
    val serverOrigin: String,
    val sessionToken: String,
    val userId: String,
    val username: String,
)

class KeystoreSessionStore(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    @Synchronized
    fun loadSession(): SavedSession? {
        val origin = prefs.getString(KEY_SERVER_ORIGIN, null) ?: return null
        val cipherBlob = prefs.getString(KEY_TOKEN_CIPHER, null) ?: return null
        val userId = prefs.getString(KEY_USER_ID, null) ?: ""
        val username = prefs.getString(KEY_USERNAME, null) ?: ""
        val token = decrypt(cipherBlob) ?: run {
            clearSession()
            return null
        }
        if (!token.startsWith("psess_")) {
            clearSession()
            return null
        }
        return SavedSession(
            serverOrigin = origin,
            sessionToken = token,
            userId = userId,
            username = username,
        )
    }

    @Synchronized
    fun saveSession(origin: String, token: String, userId: String, username: String) {
        val encrypted = encrypt(token)
        prefs.edit()
            .putString(KEY_SERVER_ORIGIN, origin)
            .putString(KEY_TOKEN_CIPHER, encrypted)
            .putString(KEY_USER_ID, userId)
            .putString(KEY_USERNAME, username)
            .apply()
    }

    @Synchronized
    fun clearSession() {
        prefs.edit()
            .remove(KEY_TOKEN_CIPHER)
            .remove(KEY_USER_ID)
            .apply()
    }

    fun lastServerOrigin(): String = prefs.getString(KEY_SERVER_ORIGIN, "") ?: ""

    fun lastUsername(): String = prefs.getString(KEY_USERNAME, "") ?: ""

    var biometricLockEnabled: Boolean
        get() = prefs.getBoolean(KEY_BIOMETRIC_LOCK, false)
        set(value) = prefs.edit().putBoolean(KEY_BIOMETRIC_LOCK, value).apply()

    var themeMode: String
        get() = prefs.getString(KEY_THEME_MODE, "system") ?: "system"
        set(value) = prefs.edit().putString(KEY_THEME_MODE, value).apply()

    private fun scopePrefix(session: SavedSession? = loadSession()): String {
        if (session == null || session.userId.isBlank()) return "anon_"
        val raw = "${session.serverOrigin.lowercase()}|${session.userId}"
        return "acct_${raw.hashCode().toUInt().toString(16)}_"
    }

    fun loadAutoBackupConfig(session: SavedSession? = loadSession()): AutoBackupConfig {
        if (session == null) return AutoBackupConfig()
        val p = scopePrefix(session)
        val rawBuckets = prefs.getString(p + KEY_BACKUP_BUCKETS, "[]") ?: "[]"
        val buckets = mutableSetOf<String>()
        try {
            val arr = JSONArray(rawBuckets)
            for (i in 0 until arr.length()) {
                val id = arr.optString(i)
                if (id.isNotBlank()) buckets.add(id)
            }
        } catch (_: Exception) {
            // Ignore malformed local bucket array
        }
        return AutoBackupConfig(
            enabled = prefs.getBoolean(p + KEY_BACKUP_ENABLED, false),
            wifiOnly = prefs.getBoolean(p + KEY_BACKUP_WIFI_ONLY, true),
            chargingOnly = prefs.getBoolean(p + KEY_BACKUP_CHARGING_ONLY, false),
            includeVideos = prefs.getBoolean(p + KEY_BACKUP_VIDEOS, true),
            isPrivate = prefs.getBoolean(p + KEY_BACKUP_PRIVATE, true),
            stripMetadata = prefs.getBoolean(p + KEY_BACKUP_STRIP_META, false),
            targetAlbumId = prefs.getString(p + KEY_BACKUP_ALBUM_ID, null)?.takeIf { it.isNotBlank() },
            selectedBuckets = buckets,
            lastRunSummary = prefs.getString(p + KEY_BACKUP_LAST_SUMMARY, null),
        )
    }

    fun saveAutoBackupConfig(cfg: AutoBackupConfig, session: SavedSession? = loadSession()) {
        if (session == null) return
        val p = scopePrefix(session)
        val arr = JSONArray()
        cfg.selectedBuckets.forEach { arr.put(it) }
        prefs.edit()
            .putBoolean(p + KEY_BACKUP_ENABLED, cfg.enabled)
            .putBoolean(p + KEY_BACKUP_WIFI_ONLY, cfg.wifiOnly)
            .putBoolean(p + KEY_BACKUP_CHARGING_ONLY, cfg.chargingOnly)
            .putBoolean(p + KEY_BACKUP_VIDEOS, cfg.includeVideos)
            .putBoolean(p + KEY_BACKUP_PRIVATE, cfg.isPrivate)
            .putBoolean(p + KEY_BACKUP_STRIP_META, cfg.stripMetadata)
            .putString(p + KEY_BACKUP_ALBUM_ID, cfg.targetAlbumId ?: "")
            .putString(p + KEY_BACKUP_BUCKETS, arr.toString())
            .apply()
    }

    fun updateBackupSummary(summary: String, session: SavedSession? = loadSession()) {
        if (session == null) return
        val p = scopePrefix(session)
        prefs.edit().putString(p + KEY_BACKUP_LAST_SUMMARY, summary).apply()
    }

    private fun getOrCreateKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = ks.getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry
        if (existing != null) return existing.secretKey

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private fun encrypt(plainText: String): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
        val iv = cipher.iv
        val cipherBytes = cipher.doFinal(plainText.toByteArray(StandardCharsets.UTF_8))
        val ivB64 = Base64.encodeToString(iv, Base64.NO_WRAP)
        val dataB64 = Base64.encodeToString(cipherBytes, Base64.NO_WRAP)
        return "$ivB64:$dataB64"
    }

    private fun decrypt(encoded: String): String? {
        return try {
            val parts = encoded.split(':', limit = 2)
            if (parts.size != 2) return null
            val iv = Base64.decode(parts[0], Base64.NO_WRAP)
            val cipherBytes = Base64.decode(parts[1], Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(128, iv))
            String(cipher.doFinal(cipherBytes), StandardCharsets.UTF_8)
        } catch (_: Exception) {
            null
        }
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "piccove_device_session_aes_v1"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val PREFS_NAME = "piccove_secure_store"

        private const val KEY_SERVER_ORIGIN = "server_origin"
        private const val KEY_TOKEN_CIPHER = "token_cipher"
        private const val KEY_USER_ID = "user_id"
        private const val KEY_USERNAME = "username"
        private const val KEY_BIOMETRIC_LOCK = "biometric_lock"
        private const val KEY_THEME_MODE = "theme_mode"

        private const val KEY_BACKUP_ENABLED = "backup_enabled"
        private const val KEY_BACKUP_WIFI_ONLY = "backup_wifi_only"
        private const val KEY_BACKUP_CHARGING_ONLY = "backup_charging_only"
        private const val KEY_BACKUP_VIDEOS = "backup_videos"
        private const val KEY_BACKUP_PRIVATE = "backup_private"
        private const val KEY_BACKUP_STRIP_META = "backup_strip_meta"
        private const val KEY_BACKUP_ALBUM_ID = "backup_album_id"
        private const val KEY_BACKUP_BUCKETS = "backup_buckets"
        private const val KEY_BACKUP_LAST_SUMMARY = "backup_last_summary"
    }
}
