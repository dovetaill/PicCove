package app.piccove.android.data

import org.json.JSONArray
import org.json.JSONObject

data class UserInfo(
    val id: String,
    val username: String,
    val isAdmin: Boolean,
    val quotaBytes: Long,
    val totpEnabled: Boolean,
) {
    companion object {
        fun fromJson(obj: JSONObject) = UserInfo(
            id = obj.optString("id"),
            username = obj.optString("username"),
            isAdmin = obj.optBoolean("is_admin", false),
            quotaBytes = obj.optLong("quota_bytes", 0L),
            totpEnabled = obj.optBoolean("totp_enabled", false),
        )
    }
}

data class AccountInfo(
    val user: UserInfo,
    val usedBytes: Long,
) {
    companion object {
        fun fromJson(obj: JSONObject) = AccountInfo(
            user = UserInfo.fromJson(obj.getJSONObject("user")),
            usedBytes = obj.optLong("used_bytes", 0L),
        )
    }
}

data class ServerSettings(
    val registrationOpen: Boolean = false,
    val videoUploadEnabled: Boolean = true,
    val maxImageBytes: Long = 25L * 1024L * 1024L,
    val maxVideoBytes: Long = 500L * 1024L * 1024L,
    val trashRetentionDays: Int = 30,
    val contactUrl: String? = null,
) {
    companion object {
        fun fromJson(obj: JSONObject) = ServerSettings(
            registrationOpen = obj.optBoolean("registration_open", false),
            videoUploadEnabled = obj.optBoolean("video_upload_enabled", true),
            maxImageBytes = obj.optLong("max_image_bytes", 25L * 1024L * 1024L),
            maxVideoBytes = obj.optLong("max_video_bytes", 500L * 1024L * 1024L),
            trashRetentionDays = obj.optInt("trash_retention_days", 30),
            contactUrl = obj.optString("contact_url").takeIf { it.isNotBlank() && it != "null" },
        )
    }
}

data class ExifInfo(
    val make: String?,
    val model: String?,
    val lensModel: String?,
    val focalLength: Double?,
    val fNumber: Double?,
    val exposureTime: String?,
    val iso: Int?,
) {
    companion object {
        fun fromJson(obj: JSONObject?): ExifInfo? {
            if (obj == null || obj.length() == 0) return null
            return ExifInfo(
                make = obj.optNullableString("make"),
                model = obj.optNullableString("model"),
                lensModel = obj.optNullableString("lens_model"),
                focalLength = if (obj.has("focal_length") && !obj.isNull("focal_length")) obj.optDouble("focal_length") else null,
                fNumber = if (obj.has("f_number") && !obj.isNull("f_number")) obj.optDouble("f_number") else null,
                exposureTime = obj.optNullableString("exposure_time"),
                iso = if (obj.has("iso") && !obj.isNull("iso")) obj.optInt("iso") else null,
            )
        }
    }
}

data class PictureItem(
    val id: String,
    val userId: String,
    val originalName: String,
    val mediaKind: String,
    val durationMs: Long?,
    val sizeBytes: Long,
    val width: Int,
    val height: Int,
    val createdAt: String,
    val takenAt: String?,
    val locationName: String?,
    val scene: String,
    val isPublic: Boolean,
    val isFavorite: Boolean,
    val url: String,
    val thumbnailUrl: String,
    val albumId: String?,
    val albumIds: List<String>,
    val trashedAt: String?,
    val purgeAt: String?,
    val moderationStatus: String,
    val exif: ExifInfo?,
    val duplicate: Boolean = false,
) {
    val isVideo: Boolean get() = mediaKind == "video"

    val cacheBusterUrl: String
        get() = if (url.isBlank()) "" else "$url?v=${sizeBytes}_${width}x${height}"

    val cacheBusterThumbUrl: String
        get() {
            val base = thumbnailUrl.ifBlank { url }
            return if (base.isBlank()) "" else "$base?v=${sizeBytes}_${width}x${height}"
        }

    fun inAlbum(targetId: String): Boolean =
        if (albumIds.isNotEmpty()) albumIds.contains(targetId) else albumId == targetId

    companion object {
        fun fromJson(obj: JSONObject): PictureItem {
            val rawAlbums = obj.optJSONArray("album_ids")
            val parsedAlbums = mutableListOf<String>()
            if (rawAlbums != null) {
                for (i in 0 until rawAlbums.length()) {
                    val v = rawAlbums.optString(i)
                    if (v.isNotBlank()) parsedAlbums.add(v)
                }
            }
            val primary = obj.optNullableString("album_id")
            if (parsedAlbums.isEmpty() && primary != null) {
                parsedAlbums.add(primary)
            }
            return PictureItem(
                id = obj.optString("id"),
                userId = obj.optString("user_id"),
                originalName = obj.optString("original_name", "未命名"),
                mediaKind = obj.optString("media_kind", "image"),
                durationMs = if (obj.has("duration_ms") && !obj.isNull("duration_ms")) obj.optLong("duration_ms") else null,
                sizeBytes = obj.optLong("size_bytes", 0L),
                width = obj.optInt("width", 0),
                height = obj.optInt("height", 0),
                createdAt = obj.optString("created_at"),
                takenAt = obj.optNullableString("taken_at"),
                locationName = obj.optNullableString("location_name"),
                scene = obj.optString("scene", "both"),
                isPublic = obj.optBoolean("is_public", true),
                isFavorite = obj.optBoolean("is_favorite", false),
                url = obj.optString("url"),
                thumbnailUrl = obj.optString("thumbnail_url"),
                albumId = primary,
                albumIds = parsedAlbums,
                trashedAt = obj.optNullableString("trashed_at"),
                purgeAt = obj.optNullableString("purge_at"),
                moderationStatus = obj.optString("moderation_status", "passed"),
                exif = ExifInfo.fromJson(obj.optJSONObject("exif_meta")),
                duplicate = obj.optBoolean("duplicate", false),
            )
        }
    }
}

data class PageResult<T>(
    val items: List<T>,
    val hasMore: Boolean,
    val total: Int,
    val trashBytes: Long = 0L,
    val retentionDays: Int = 30,
)

data class AlbumItem(
    val id: String,
    val name: String,
    val description: String?,
    val parentId: String?,
    val coverId: String?,
    val coverImageId: String?,
    val imageCount: Int,
) {
    companion object {
        fun fromJson(obj: JSONObject) = AlbumItem(
            id = obj.optString("id"),
            name = obj.optString("name"),
            description = obj.optNullableString("description"),
            parentId = obj.optNullableString("parent_id"),
            coverId = obj.optNullableString("cover_id"),
            coverImageId = obj.optNullableString("cover_image_id"),
            imageCount = obj.optInt("image_count", 0),
        )
    }
}

data class PersonClusterItem(
    val id: String,
    val name: String?,
    val imageCount: Int,
    val coverFaceId: String?,
    val isSingleton: Boolean,
    val hidden: Boolean,
) {
    companion object {
        fun fromJson(obj: JSONObject) = PersonClusterItem(
            id = obj.optString("id"),
            name = obj.optNullableString("name"),
            imageCount = obj.optInt("image_count", 0),
            coverFaceId = obj.optNullableString("cover_face_id"),
            isSingleton = obj.optBoolean("is_singleton", false),
            hidden = obj.optBoolean("hidden", false),
        )
    }
}

data class PlaceBucketItem(
    val name: String,
    val placePath: String?,
    val count: Int,
    val coverId: String?,
) {
    companion object {
        fun fromJson(obj: JSONObject) = PlaceBucketItem(
            name = obj.optString("name"),
            placePath = obj.optNullableString("place_path"),
            count = obj.optInt("count", 0),
            coverId = obj.optNullableString("cover_id"),
        )
    }
}

data class AiCategoryBucket(
    val category: String,
    val count: Int,
    val coverId: String?,
)

data class SmartSummaryData(
    val categories: List<AiCategoryBucket>,
    val cities: List<PlaceBucketItem>,
) {
    companion object {
        fun fromJson(obj: JSONObject): SmartSummaryData {
            val cats = mutableListOf<AiCategoryBucket>()
            val catArr = obj.optJSONArray("categories") ?: JSONArray()
            for (i in 0 until catArr.length()) {
                val c = catArr.getJSONObject(i)
                cats.add(
                    AiCategoryBucket(
                        category = c.optString("category"),
                        count = c.optInt("count", 0),
                        coverId = c.optNullableString("cover_id"),
                    ),
                )
            }
            val cities = mutableListOf<PlaceBucketItem>()
            val placesObj = obj.optJSONObject("places_summary")
            val cityArr = placesObj?.optJSONArray("cities") ?: JSONArray()
            for (i in 0 until cityArr.length()) {
                cities.add(PlaceBucketItem.fromJson(cityArr.getJSONObject(i)))
            }
            return SmartSummaryData(categories = cats, cities = cities)
        }
    }
}

data class ShareRecord(
    val id: String,
    val targetId: String,
    val isAlbum: Boolean,
    val title: String,
    val url: String,
    val expiresAt: String?,
    val maxViews: Int?,
    val viewCount: Int,
    val hasPassword: Boolean,
    val allowDownload: Boolean,
) {
    companion object {
        fun fromImageJson(obj: JSONObject, fallbackImageId: String = "") = ShareRecord(
            id = obj.optString("id"),
            targetId = obj.optString("image_id", fallbackImageId),
            isAlbum = false,
            title = obj.optString("original_name", "单图分享"),
            url = obj.optString("url"),
            expiresAt = obj.optNullableString("expires_at"),
            maxViews = if (obj.has("max_views") && !obj.isNull("max_views")) obj.optInt("max_views") else null,
            viewCount = obj.optInt("view_count", 0),
            hasPassword = obj.optBoolean("has_password", false),
            allowDownload = obj.optBoolean("allow_download", true),
        )

        fun fromAlbumJson(obj: JSONObject, fallbackAlbumId: String = "") = ShareRecord(
            id = obj.optString("id"),
            targetId = obj.optString("album_id", fallbackAlbumId),
            isAlbum = true,
            title = obj.optString("album_name", "相册分享"),
            url = obj.optString("url"),
            expiresAt = obj.optNullableString("expires_at"),
            maxViews = if (obj.has("max_views") && !obj.isNull("max_views")) obj.optInt("max_views") else null,
            viewCount = obj.optInt("view_count", 0),
            hasPassword = obj.optBoolean("has_password", false),
            allowDownload = obj.optBoolean("allow_download", true),
        )
    }
}

data class SessionRecord(
    val id: String,
    val kind: String,
    val deviceName: String,
    val createdAt: String,
    val lastUsedAt: String,
    val expiresAt: String,
    val isCurrent: Boolean,
) {
    companion object {
        fun fromJson(obj: JSONObject) = SessionRecord(
            id = obj.optString("id"),
            kind = obj.optString("kind", "web"),
            deviceName = obj.optString("device_name", "设备"),
            createdAt = obj.optString("created_at"),
            lastUsedAt = obj.optString("last_used_at"),
            expiresAt = obj.optString("expires_at"),
            isCurrent = obj.optBoolean("is_current", false),
        )
    }
}

data class AutoBackupConfig(
    val enabled: Boolean = false,
    val wifiOnly: Boolean = true,
    val chargingOnly: Boolean = false,
    val includeVideos: Boolean = true,
    val isPrivate: Boolean = true,
    val stripMetadata: Boolean = false,
    val targetAlbumId: String? = null,
    val selectedBuckets: Set<String> = emptySet(),
    val lastRunSummary: String? = null,
)

data class MediaBucket(
    val bucketId: String,
    val bucketName: String,
    val count: Int,
)

data class UploadQueueEntry(
    val localId: String,
    val name: String,
    val progress: Int,
    val status: String,
    val error: String? = null,
    val result: PictureItem? = null,
)

fun JSONObject.optNullableString(key: String): String? {
    if (!has(key) || isNull(key)) return null
    val v = optString(key)
    return if (v.isEmpty() || v == "null") null else v
}

fun formatBytes(bytes: Long): String {
    val mib = 1024.0 * 1024.0
    val gib = 1024.0 * mib
    return when {
        bytes < 1024L -> "$bytes B"
        bytes < mib -> String.format("%.1f KiB", bytes / 1024.0)
        bytes < gib -> String.format("%.1f MiB", bytes / mib)
        else -> String.format("%.2f GiB", bytes / gib)
    }
}

fun formatDurationMs(ms: Long?): String {
    if (ms == null || ms < 0L) return ""
    val totalSec = ms / 1000L
    val h = totalSec / 3600L
    val m = (totalSec % 3600L) / 60L
    val s = totalSec % 60L
    return if (h > 0) String.format("%d:%02d:%02d", h, m, s) else String.format("%02d:%02d", m, s)
}
