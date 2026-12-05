package app.piccove.android.data

import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import app.piccove.android.BoundedStreams
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.Interceptor
import okhttp3.MediaType
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.MultipartBody
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okio.BufferedSink
import okio.source
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

class ApiException(
    val statusCode: Int,
    override val message: String,
) : IOException(message)

data class AuthSessionResponse(
    val sessionToken: String,
    val expiresAt: String,
    val user: UserInfo,
)

object PicCoveHttp {
    private data class ActiveCredentials(
        val origin: String,
        val scheme: String,
        val host: String,
        val port: Int,
        val token: String,
    )

    private val activeCredentials = AtomicReference<ActiveCredentials?>(null)
    @Volatile
    var onUnauthorized: (() -> Unit)? = null

    fun updateCredentials(origin: String, token: String) {
        val clean = origin.trimEnd('/')
        val parsed = clean.toHttpUrl()
        activeCredentials.set(
            ActiveCredentials(
                origin = clean,
                scheme = parsed.scheme,
                host = parsed.host,
                port = parsed.port,
                token = token,
            ),
        )
    }

    fun clearCredentials() {
        activeCredentials.set(null)
    }

    private val authInterceptor = Interceptor { chain ->
        val req = chain.request()
        val cred = activeCredentials.get()
        if (cred == null || cred.token.isBlank()) {
            return@Interceptor chain.proceed(req)
        }
        val sameOrigin = req.url.scheme.equals(cred.scheme, ignoreCase = true) &&
            req.url.host.equals(cred.host, ignoreCase = true) &&
            req.url.port == cred.port
        val usedBearer = if (sameOrigin) {
            req.header("Authorization") ?: "Bearer ${cred.token}"
        } else {
            null
        }
        val finalReq = if (sameOrigin && req.header("Authorization") == null) {
            req.newBuilder()
                .header("Authorization", "Bearer ${cred.token}")
                .build()
        } else {
            req
        }
        val res = chain.proceed(finalReq)
        if (res.code == 401 &&
            sameOrigin &&
            usedBearer == "Bearer ${cred.token}" &&
            activeCredentials.get() == cred &&
            !req.url.encodedPath.startsWith("/api/v1/auth/")
        ) {
            onUnauthorized?.invoke()
        }
        res
    }

    val apiClient: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(45, TimeUnit.SECONDS)
        .writeTimeout(180, TimeUnit.SECONDS)
        .followRedirects(false)
        .followSslRedirects(false)
        .addInterceptor(authInterceptor)
        .build()

    val mediaClient: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(60, TimeUnit.SECONDS)
        .followRedirects(true)
        .followSslRedirects(true)
        .addInterceptor(authInterceptor)
        .build()
}

class PicCoveApi(
    val serverOrigin: String,
    private val sessionToken: String = "",
) {
    private val base = serverOrigin.trimEnd('/')

    private fun buildRequest(path: String): Request.Builder {
        val builder = Request.Builder().url("$base$path")
            .header("Accept", "application/json")
        if (sessionToken.isNotBlank()) {
            builder.header("Authorization", "Bearer $sessionToken")
        }
        return builder
    }

    private suspend fun requestJson(req: Request): JSONObject = withContext(Dispatchers.IO) {
        PicCoveHttp.apiClient.newCall(req).execute().use { res ->
            val bodyBytes = res.body?.byteStream()?.use {
                BoundedStreams.readLimited(it, MAX_JSON_BYTES)
            } ?: ByteArray(0)
            val text = String(bodyBytes, Charsets.UTF_8)
            if (!res.isSuccessful) {
                throw parseError(res.code, text)
            }
            if (text.isBlank()) JSONObject() else JSONObject(text)
        }
    }

    private suspend fun requestJsonArray(req: Request): JSONArray = withContext(Dispatchers.IO) {
        PicCoveHttp.apiClient.newCall(req).execute().use { res ->
            val bodyBytes = res.body?.byteStream()?.use {
                BoundedStreams.readLimited(it, MAX_JSON_BYTES)
            } ?: ByteArray(0)
            val text = String(bodyBytes, Charsets.UTF_8)
            if (!res.isSuccessful) {
                throw parseError(res.code, text)
            }
            if (text.isBlank()) JSONArray() else JSONArray(text)
        }
    }

    private suspend fun requestUnit(req: Request) = withContext(Dispatchers.IO) {
        PicCoveHttp.apiClient.newCall(req).execute().use { res ->
            val bodyBytes = res.body?.byteStream()?.use {
                BoundedStreams.readLimited(it, MAX_JSON_BYTES)
            } ?: ByteArray(0)
            if (!res.isSuccessful) {
                throw parseError(res.code, String(bodyBytes, Charsets.UTF_8))
            }
        }
    }

    private fun parseError(code: Int, rawBody: String): ApiException {
        val msg = try {
            val obj = JSONObject(rawBody)
            obj.optNullableString("error")
                ?: obj.optNullableString("message")
                ?: rawBody.take(180).ifBlank { "请求失败 (HTTP $code)" }
        } catch (_: Exception) {
            rawBody.take(180).ifBlank { "请求失败 (HTTP $code)" }
        }
        return ApiException(code, msg)
    }

    suspend fun fetchSettings(): ServerSettings {
        val obj = requestJson(buildRequest("/api/v1/settings").get().build())
        return ServerSettings.fromJson(obj)
    }

    suspend fun deviceLogin(
        username: String,
        password: String,
        code: String,
        deviceName: String,
    ): AuthSessionResponse {
        val payload = JSONObject()
            .put("username", username.trim())
            .put("password", password)
            .put("code", code.trim())
            .put("device_name", deviceName.trim())
        val req = buildRequest("/api/v1/auth/device-login")
            .post(payload.toString().toRequestBody(JSON_MEDIA))
            .build()
        val obj = requestJson(req)
        return AuthSessionResponse(
            sessionToken = obj.getString("session_token"),
            expiresAt = obj.optString("expires_at"),
            user = UserInfo.fromJson(obj.getJSONObject("user")),
        )
    }

    suspend fun consumeDevicePair(pairCode: String, deviceName: String): AuthSessionResponse {
        val payload = JSONObject()
            .put("pair_code", pairCode.trim())
            .put("device_name", deviceName.trim())
        val req = buildRequest("/api/v1/auth/device-pair/consume")
            .post(payload.toString().toRequestBody(JSON_MEDIA))
            .build()
        val obj = requestJson(req)
        return AuthSessionResponse(
            sessionToken = obj.getString("session_token"),
            expiresAt = obj.optString("expires_at"),
            user = UserInfo.fromJson(obj.getJSONObject("user")),
        )
    }

    suspend fun fetchMe(): AccountInfo {
        val obj = requestJson(buildRequest("/api/v1/me").get().build())
        return AccountInfo.fromJson(obj)
    }

    suspend fun logout() {
        requestUnit(buildRequest("/api/v1/auth/logout").post(EMPTY_JSON).build())
    }

    suspend fun listSessions(): List<SessionRecord> {
        val arr = requestJsonArray(buildRequest("/api/v1/me/sessions").get().build())
        return List(arr.length()) { idx -> SessionRecord.fromJson(arr.getJSONObject(idx)) }
    }

    suspend fun revokeSession(id: String) {
        requestUnit(buildRequest("/api/v1/me/sessions/$id").delete().build())
    }

    suspend fun revokeOtherSessions(): Int {
        val obj = requestJson(
            buildRequest("/api/v1/me/sessions/revoke-others").post(EMPTY_JSON).build(),
        )
        return obj.optInt("revoked", 0)
    }

    suspend fun listImages(
        page: Int = 1,
        scene: String? = null,
        mediaKind: String? = null,
        favorite: Boolean? = null,
        albumId: String? = null,
        personId: String? = null,
        placePath: String? = null,
        aiCategory: String? = null,
        query: String? = null,
    ): PageResult<PictureItem> {
        val urlBuilder = "$base/api/v1/images".toHttpUrl().newBuilder()
            .addQueryParameter("page", page.toString())
            .addQueryParameter("sort", "timeline")
        if (!scene.isNullOrBlank()) urlBuilder.addQueryParameter("scene", scene)
        if (!mediaKind.isNullOrBlank()) urlBuilder.addQueryParameter("media_kind", mediaKind)
        if (favorite == true) urlBuilder.addQueryParameter("favorite", "true")
        if (!albumId.isNullOrBlank()) urlBuilder.addQueryParameter("album_id", albumId)
        if (!personId.isNullOrBlank()) urlBuilder.addQueryParameter("person_id", personId)
        if (!placePath.isNullOrBlank()) urlBuilder.addQueryParameter("place_path", placePath)
        if (!aiCategory.isNullOrBlank()) urlBuilder.addQueryParameter("ai_category", aiCategory)
        if (!query.isNullOrBlank()) urlBuilder.addQueryParameter("q", query.trim())

        val req = Request.Builder().url(urlBuilder.build())
            .header("Accept", "application/json")
            .apply {
                if (sessionToken.isNotBlank()) header("Authorization", "Bearer $sessionToken")
            }
            .get()
            .build()
        val obj = requestJson(req)
        val arr = obj.optJSONArray("items") ?: JSONArray()
        val items = List(arr.length()) { i -> PictureItem.fromJson(arr.getJSONObject(i)) }
        return PageResult(
            items = items,
            hasMore = obj.optBoolean("has_more", false),
            total = obj.optInt("total", items.size),
        )
    }

    suspend fun uploadMedia(
        context: Context,
        uri: Uri,
        isPrivate: Boolean,
        stripMetadata: Boolean,
        scene: String = "album",
        albumId: String? = null,
        onProgress: (Int) -> Unit = {},
    ): PictureItem = withContext(Dispatchers.IO) {
        val resolver = context.contentResolver
        val meta = queryUriMeta(resolver, uri)
        val mime = (resolver.getType(uri) ?: guessMime(meta.displayName)).lowercase()
        val isVideo = mime.startsWith("video/")
        val isHeifOrAvif = mime.contains("heic") ||
            mime.contains("heif") ||
            mime.contains("avif") ||
            meta.displayName.lowercase().let {
                it.endsWith(".heic") || it.endsWith(".heif") || it.endsWith(".avif")
            }

        val multipart = MultipartBody.Builder().setType(MultipartBody.FORM)
        if (isHeifOrAvif) {
            val webpBytes = transcodeUriToWebp(resolver, uri)
            val convertedName = replaceExtension(meta.displayName, "webp")
            multipart.addFormDataPart(
                "file",
                convertedName,
                CountingBytesRequestBody(webpBytes, "image/webp".toMediaType(), onProgress),
            )
        } else {
            val body = StreamingUriRequestBody(
                resolver = resolver,
                uri = uri,
                contentType = mime.toMediaType(),
                knownSize = meta.sizeBytes,
                onProgress = onProgress,
            )
            multipart.addFormDataPart("file", meta.displayName, body)
            if (isVideo) {
                extractVideoPosterWebp(context, uri)?.let { posterBytes ->
                    multipart.addFormDataPart(
                        "poster",
                        "poster.webp",
                        posterBytes.toRequestBody("image/webp".toMediaType()),
                    )
                }
            }
        }

        val urlBuilder = "$base/api/v1/images".toHttpUrl().newBuilder()
            .addQueryParameter("private", isPrivate.toString())
            .addQueryParameter("strip_metadata", stripMetadata.toString())
            .addQueryParameter("scene", scene)
        if (!albumId.isNullOrBlank()) {
            urlBuilder.addQueryParameter("album_id", albumId)
        }

        val req = Request.Builder()
            .url(urlBuilder.build())
            .header("Accept", "application/json")
            .apply {
                if (sessionToken.isNotBlank()) header("Authorization", "Bearer $sessionToken")
            }
            .post(multipart.build())
            .build()

        val obj = requestJson(req)
        PictureItem.fromJson(obj)
    }

    suspend fun updateImage(
        id: String,
        originalName: String? = null,
        isFavorite: Boolean? = null,
        scene: String? = null,
        albumIds: List<String>? = null,
        locationName: String? = null,
        includeLocation: Boolean = false,
    ) {
        val payload = JSONObject()
        if (originalName != null) payload.put("original_name", originalName)
        if (isFavorite != null) payload.put("is_favorite", isFavorite)
        if (scene != null) payload.put("scene", scene)
        if (albumIds != null) {
            val arr = JSONArray()
            albumIds.distinct().forEach { arr.put(it) }
            payload.put("album_ids", arr)
        }
        if (includeLocation) {
            payload.put("location_name", locationName ?: JSONObject.NULL)
        }
        requestUnit(
            buildRequest("/api/v1/images/$id")
                .patch(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
    }

    suspend fun updateVisibility(id: String, isPublic: Boolean) {
        val payload = JSONObject().put("is_public", isPublic)
        requestUnit(
            buildRequest("/api/v1/images/$id/visibility")
                .patch(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
    }

    suspend fun rotateImage(id: String, clockwise: Boolean): PictureItem {
        val payload = JSONObject()
            .put("direction", if (clockwise) "cw" else "ccw")
        val obj = requestJson(
            buildRequest("/api/v1/images/$id/rotate")
                .post(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
        return PictureItem.fromJson(obj)
    }

    suspend fun trashSingle(id: String) {
        requestUnit(buildRequest("/api/v1/images/$id/trash").post(EMPTY_JSON).build())
    }

    suspend fun batchImages(
        ids: List<String>,
        action: String,
        albumId: String? = null,
        isFavorite: Boolean? = null,
        isPublic: Boolean? = null,
        scene: String? = null,
        takenAtIso: String? = null,
        shiftMinutes: Int? = null,
        clearTakenAt: Boolean = false,
        prefix: String? = null,
    ): Int {
        val idArray = JSONArray()
        ids.forEach { idArray.put(it) }
        val payload = JSONObject()
            .put("ids", idArray)
            .put("action", action)
        if (albumId != null) payload.put("album_id", albumId)
        if (isFavorite != null) payload.put("is_favorite", isFavorite)
        if (isPublic != null) payload.put("is_public", isPublic)
        if (scene != null) payload.put("scene", scene)
        if (takenAtIso != null) payload.put("taken_at", takenAtIso)
        if (shiftMinutes != null) payload.put("shift_minutes", shiftMinutes)
        if (clearTakenAt) payload.put("clear_taken_at", true)
        if (prefix != null) payload.put("prefix", prefix)

        val obj = requestJson(
            buildRequest("/api/v1/images/batch")
                .post(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
        return obj.optInt("processed", ids.size)
    }

    suspend fun listAlbums(): List<AlbumItem> {
        val arr = requestJsonArray(buildRequest("/api/v1/albums").get().build())
        return List(arr.length()) { idx -> AlbumItem.fromJson(arr.getJSONObject(idx)) }
    }

    suspend fun createAlbum(name: String, description: String, parentId: String? = null): AlbumItem {
        val payload = JSONObject()
            .put("name", name.trim())
            .put("description", description.trim())
        if (!parentId.isNullOrBlank()) payload.put("parent_id", parentId)
        val obj = requestJson(
            buildRequest("/api/v1/albums")
                .post(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
        return AlbumItem.fromJson(obj)
    }

    suspend fun updateAlbum(
        id: String,
        name: String,
        description: String,
        coverImageId: String? = null,
        updateCover: Boolean = false,
    ): AlbumItem {
        val payload = JSONObject()
            .put("name", name.trim())
            .put("description", description.trim())
        if (updateCover) {
            payload.put("cover_image_id", coverImageId ?: JSONObject.NULL)
        }
        val obj = requestJson(
            buildRequest("/api/v1/albums/$id")
                .patch(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
        return AlbumItem.fromJson(obj)
    }

    suspend fun deleteAlbum(id: String) {
        requestUnit(buildRequest("/api/v1/albums/$id").delete().build())
    }

    suspend fun fetchSmartSummary(): SmartSummaryData {
        val obj = requestJson(buildRequest("/api/v1/albums/smart").get().build())
        return SmartSummaryData.fromJson(obj)
    }

    suspend fun listPeople(
        includeSingletons: Boolean = false,
        includeHidden: Boolean = false,
    ): List<PersonClusterItem> {
        val path = "/api/v1/albums/smart/people?include_singletons=$includeSingletons&include_hidden=$includeHidden"
        val arr = requestJsonArray(buildRequest(path).get().build())
        return List(arr.length()) { idx -> PersonClusterItem.fromJson(arr.getJSONObject(idx)) }
    }

    suspend fun updatePerson(
        personId: String,
        name: String? = null,
        includeName: Boolean = false,
        hidden: Boolean? = null,
        coverFaceId: String? = null,
    ) {
        val payload = JSONObject()
        if (includeName) payload.put("name", name?.trim()?.ifBlank { null } ?: JSONObject.NULL)
        if (hidden != null) payload.put("hidden", hidden)
        if (coverFaceId != null) payload.put("cover_face_id", coverFaceId)
        requestJson(
            buildRequest("/api/v1/albums/smart/people/$personId")
                .patch(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
    }

    suspend fun listTrash(page: Int = 1): PageResult<PictureItem> {
        val obj = requestJson(buildRequest("/api/v1/trash?page=$page").get().build())
        val arr = obj.optJSONArray("items") ?: JSONArray()
        val items = List(arr.length()) { idx -> PictureItem.fromJson(arr.getJSONObject(idx)) }
        return PageResult(
            items = items,
            hasMore = obj.optBoolean("has_more", false),
            total = obj.optInt("total", items.size),
            trashBytes = obj.optLong("trash_bytes", 0L),
            retentionDays = obj.optInt("retention_days", 30),
        )
    }

    suspend fun restoreTrash(ids: List<String>) {
        val arr = JSONArray().apply { ids.forEach { put(it) } }
        val payload = JSONObject().put("ids", arr)
        requestJson(
            buildRequest("/api/v1/trash/restore")
                .post(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
    }

    suspend fun purgeTrash(ids: List<String>) {
        val arr = JSONArray().apply { ids.forEach { put(it) } }
        val payload = JSONObject().put("ids", arr)
        requestJson(
            buildRequest("/api/v1/trash/purge")
                .post(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
    }

    suspend fun emptyTrash() {
        requestJson(buildRequest("/api/v1/trash").delete().build())
    }

    suspend fun createShare(
        targetId: String,
        isAlbum: Boolean,
        ttlHours: Int?,
        maxViews: Int?,
        password: String?,
        allowDownload: Boolean,
    ): ShareRecord {
        val payload = JSONObject()
            .put("allow_download", allowDownload)
        if (ttlHours != null && ttlHours > 0) {
            payload.put("ttl_hours", ttlHours)
        } else {
            payload.put("forever", true)
        }
        if (maxViews != null && maxViews > 0) {
            payload.put("max_views", maxViews)
        }
        if (!password.isNullOrBlank()) {
            payload.put("password", password)
        }
        val endpoint = if (isAlbum) "/api/v1/albums/$targetId/shares" else "/api/v1/images/$targetId/shares"
        val obj = requestJson(
            buildRequest(endpoint)
                .post(payload.toString().toRequestBody(JSON_MEDIA))
                .build(),
        )
        return if (isAlbum) {
            ShareRecord.fromAlbumJson(obj, targetId)
        } else {
            ShareRecord.fromImageJson(obj, targetId)
        }
    }

    suspend fun listMyShares(): List<ShareRecord> {
        val obj = requestJson(buildRequest("/api/v1/me/shares").get().build())
        val out = mutableListOf<ShareRecord>()
        val imgArr = obj.optJSONArray("image_shares") ?: JSONArray()
        for (i in 0 until imgArr.length()) {
            out.add(ShareRecord.fromImageJson(imgArr.getJSONObject(i)))
        }
        val albArr = obj.optJSONArray("album_shares") ?: JSONArray()
        for (i in 0 until albArr.length()) {
            out.add(ShareRecord.fromAlbumJson(albArr.getJSONObject(i)))
        }
        return out
    }

    suspend fun revokeShare(record: ShareRecord) {
        val path = if (record.isAlbum) {
            "/api/v1/albums/${record.targetId}/shares/${record.id}"
        } else {
            "/api/v1/images/${record.targetId}/shares/${record.id}"
        }
        requestUnit(buildRequest(path).delete().build())
    }

    fun imageThumbUrl(imageId: String): String = "$base/api/v1/images/$imageId/thumbnail"

    fun faceThumbUrl(faceId: String): String = "$base/api/v1/faces/$faceId/thumbnail"

    companion object {
        private const val MAX_JSON_BYTES = 4 * 1024 * 1024
        private val JSON_MEDIA = "application/json; charset=utf-8".toMediaType()
        private val EMPTY_JSON = "{}".toRequestBody(JSON_MEDIA)

        private data class UriMeta(val displayName: String, val sizeBytes: Long)

        private fun queryUriMeta(resolver: ContentResolver, uri: Uri): UriMeta {
            var name = "upload_${System.currentTimeMillis()}"
            var size = -1L
            resolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
                        name = cursor.getString(nameIdx) ?: name
                    }
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        size = cursor.getLong(sizeIdx)
                    }
                }
            }
            return UriMeta(name, size)
        }

        private fun guessMime(name: String): String {
            val lower = name.lowercase()
            return when {
                lower.endsWith(".jpg") || lower.endsWith(".jpeg") -> "image/jpeg"
                lower.endsWith(".png") -> "image/png"
                lower.endsWith(".webp") -> "image/webp"
                lower.endsWith(".gif") -> "image/gif"
                lower.endsWith(".heic") || lower.endsWith(".heif") -> "image/heic"
                lower.endsWith(".avif") -> "image/avif"
                lower.endsWith(".mp4") || lower.endsWith(".m4v") -> "video/mp4"
                lower.endsWith(".mov") -> "video/quicktime"
                lower.endsWith(".webm") -> "video/webm"
                else -> "application/octet-stream"
            }
        }

        private fun replaceExtension(name: String, newExt: String): String {
            val dot = name.lastIndexOf('.')
            return if (dot > 0) "${name.substring(0, dot)}.$newExt" else "$name.$newExt"
        }

        private fun compressWebp(bitmap: Bitmap, quality: Int): ByteArray {
            val out = ByteArrayOutputStream()
            @Suppress("DEPRECATION")
            val format = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                Bitmap.CompressFormat.WEBP_LOSSY
            } else {
                Bitmap.CompressFormat.WEBP
            }
            bitmap.compress(format, quality, out)
            return out.toByteArray()
        }

        private fun transcodeUriToWebp(resolver: ContentResolver, uri: Uri): ByteArray {
            val bitmap = resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it) }
                ?: throw IOException("系统无法解码该 HEIC/AVIF 图片")
            try {
                return compressWebp(bitmap, 92)
            } finally {
                bitmap.recycle()
            }
        }

        private fun extractVideoPosterWebp(context: Context, uri: Uri): ByteArray? {
            val retriever = MediaMetadataRetriever()
            return try {
                retriever.setDataSource(context, uri)
                val frame = retriever.getFrameAtTime(0, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
                    ?: retriever.frameAtTime
                    ?: return null
                try {
                    compressWebp(frame, 86)
                } finally {
                    frame.recycle()
                }
            } catch (_: Exception) {
                null
            } finally {
                try {
                    retriever.release()
                } catch (_: Exception) {
                }
            }
        }
    }
}

private class StreamingUriRequestBody(
    private val resolver: ContentResolver,
    private val uri: Uri,
    private val contentType: MediaType,
    private val knownSize: Long,
    private val onProgress: (Int) -> Unit,
) : RequestBody() {
    override fun contentType(): MediaType = contentType

    override fun contentLength(): Long = if (knownSize > 0L) knownSize else -1L

    override fun writeTo(sink: BufferedSink) {
        val stream = resolver.openInputStream(uri)
            ?: throw IOException("无法打开待上传文件")
        stream.source().use { source ->
            var written = 0L
            var lastReported = -1
            while (true) {
                val read = source.read(sink.buffer, 16_384L)
                if (read == -1L) break
                sink.flush()
                written += read
                if (knownSize > 0L) {
                    val pct = ((written * 100L) / knownSize).toInt().coerceIn(0, 99)
                    if (pct != lastReported) {
                        lastReported = pct
                        onProgress(pct)
                    }
                }
            }
            onProgress(100)
        }
    }
}

private class CountingBytesRequestBody(
    private val bytes: ByteArray,
    private val contentType: MediaType,
    private val onProgress: (Int) -> Unit,
) : RequestBody() {
    override fun contentType(): MediaType = contentType
    override fun contentLength(): Long = bytes.size.toLong()

    override fun writeTo(sink: BufferedSink) {
        var offset = 0
        val chunk = 16_384
        while (offset < bytes.size) {
            val count = minOf(chunk, bytes.size - offset)
            sink.write(bytes, offset, count)
            sink.flush()
            offset += count
            val pct = ((offset.toLong() * 100L) / bytes.size.coerceAtLeast(1)).toInt().coerceIn(0, 100)
            onProgress(pct)
        }
    }
}
