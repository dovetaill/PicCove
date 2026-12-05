package app.piccove.android.data

import android.content.ContentUris
import android.content.Context
import android.net.Uri
import android.provider.MediaStore
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.TimeUnit

class AutoBackupWorker(
    appContext: Context,
    params: WorkerParameters,
) : CoroutineWorker(appContext, params) {

    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val store = KeystoreSessionStore(applicationContext)
        val session = store.loadSession() ?: return@withContext Result.success()
        val cfg = store.loadAutoBackupConfig(session)
        val forceImmediate = inputData.getBoolean(KEY_FORCE_IMMEDIATE, false)
        if (!cfg.enabled && !forceImmediate) return@withContext Result.success()

        PicCoveHttp.updateCredentials(session.serverOrigin, session.sessionToken)
        val api = PicCoveApi(session.serverOrigin, session.sessionToken)
        val db = BackupDatabase(applicationContext)
        val accountPrefix = "${session.serverOrigin}|${session.userId}|"

        val candidates = queryLocalMediaCandidates(
            context = applicationContext,
            db = db,
            accountPrefix = accountPrefix,
            includeVideos = cfg.includeVideos,
            selectedBuckets = cfg.selectedBuckets,
            limit = 80,
        )
        var uploaded = 0
        var failed = 0

        for (item in candidates) {
            if (isStopped) break
            val key = "$accountPrefix${item.uri}"
            try {
                val saved = api.uploadMedia(
                    context = applicationContext,
                    uri = item.uri,
                    isPrivate = cfg.isPrivate,
                    stripMetadata = cfg.stripMetadata,
                    scene = "album",
                    albumId = cfg.targetAlbumId,
                )
                if (saved.duplicate && !cfg.targetAlbumId.isNullOrBlank() && !saved.inAlbum(cfg.targetAlbumId)) {
                    api.batchImages(
                        ids = listOf(saved.id),
                        action = "add_album",
                        albumId = cfg.targetAlbumId,
                    )
                }
                db.markBackedUp(key, item.sizeBytes, item.modifiedSec)
                uploaded++
            } catch (e: ApiException) {
                if (e.statusCode == 401) {
                    return@withContext Result.failure()
                }
                failed++
            } catch (_: Exception) {
                failed++
            }
        }

        val stamp = SimpleDateFormat("MM-dd HH:mm", Locale.getDefault()).format(Date())
        val summary = "$stamp · 新增备份 $uploaded 项" +
            if (failed > 0) "，失败 $failed 项" else ""
        store.updateBackupSummary(summary, session)
        if (failed > 0 && uploaded == 0) Result.retry() else Result.success()
    }

    companion object {
        private const val PERIODIC_WORK_NAME = "piccove_auto_backup_periodic"
        private const val IMMEDIATE_WORK_NAME = "piccove_auto_backup_now"
        const val KEY_FORCE_IMMEDIATE = "force_immediate"

        fun schedule(context: Context, cfg: AutoBackupConfig) {
            val wm = WorkManager.getInstance(context.applicationContext)
            if (!cfg.enabled) {
                wm.cancelUniqueWork(PERIODIC_WORK_NAME)
                return
            }
            val constraints = Constraints.Builder()
                .setRequiredNetworkType(
                    if (cfg.wifiOnly) NetworkType.UNMETERED else NetworkType.CONNECTED,
                )
                .setRequiresCharging(cfg.chargingOnly)
                .setRequiresBatteryNotLow(true)
                .build()

            val req = PeriodicWorkRequestBuilder<AutoBackupWorker>(6, TimeUnit.HOURS)
                .setConstraints(constraints)
                .build()
            wm.enqueueUniquePeriodicWork(
                PERIODIC_WORK_NAME,
                ExistingPeriodicWorkPolicy.UPDATE,
                req,
            )
        }

        fun triggerNow(context: Context) {
            val req = OneTimeWorkRequestBuilder<AutoBackupWorker>()
                .setInputData(
                    androidx.work.workDataOf(KEY_FORCE_IMMEDIATE to true),
                )
                .setConstraints(
                    Constraints.Builder()
                        .setRequiredNetworkType(NetworkType.CONNECTED)
                        .build(),
                )
                .build()
            WorkManager.getInstance(context.applicationContext)
                .enqueueUniqueWork(IMMEDIATE_WORK_NAME, ExistingWorkPolicy.REPLACE, req)
        }
    }
}

data class LocalMediaCandidate(
    val uri: Uri,
    val bucketId: String,
    val sizeBytes: Long,
    val modifiedSec: Long,
)

fun scanLocalMediaBuckets(context: Context, includeVideos: Boolean): List<MediaBucket> {
    val counts = linkedMapOf<String, Pair<String, Int>>()
    val collections = mutableListOf(MediaStore.Images.Media.EXTERNAL_CONTENT_URI)
    if (includeVideos) {
        collections.add(MediaStore.Video.Media.EXTERNAL_CONTENT_URI)
    }
    val projection = arrayOf(
        MediaStore.MediaColumns.BUCKET_ID,
        MediaStore.MediaColumns.BUCKET_DISPLAY_NAME,
    )
    for (collection in collections) {
        try {
            context.contentResolver.query(
                collection,
                projection,
                null,
                null,
                "${MediaStore.MediaColumns.DATE_MODIFIED} DESC",
            )?.use { cursor ->
                val idCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_ID)
                val nameCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_DISPLAY_NAME)
                while (cursor.moveToNext()) {
                    val bucketId = if (idCol >= 0) cursor.getString(idCol) ?: "default" else "default"
                    val bucketName = (if (nameCol >= 0) cursor.getString(nameCol) else null)
                        ?.takeIf { it.isNotBlank() } ?: "内部存储"
                    val prev = counts[bucketId]
                    counts[bucketId] = bucketName to ((prev?.second ?: 0) + 1)
                }
            }
        } catch (_: SecurityException) {
            // Permission not granted yet
        }
    }
    return counts.entries
        .map { MediaBucket(it.key, it.value.first, it.value.second) }
        .sortedByDescending { it.count }
}

private fun queryLocalMediaCandidates(
    context: Context,
    db: BackupDatabase,
    accountPrefix: String,
    includeVideos: Boolean,
    selectedBuckets: Set<String>,
    limit: Int,
): List<LocalMediaCandidate> {
    val out = mutableListOf<LocalMediaCandidate>()
    val collections = mutableListOf(MediaStore.Images.Media.EXTERNAL_CONTENT_URI)
    if (includeVideos) {
        collections.add(MediaStore.Video.Media.EXTERNAL_CONTENT_URI)
    }
    val projection = arrayOf(
        MediaStore.MediaColumns._ID,
        MediaStore.MediaColumns.BUCKET_ID,
        MediaStore.MediaColumns.SIZE,
        MediaStore.MediaColumns.DATE_MODIFIED,
    )
    for (collection in collections) {
        if (out.size >= limit) break
        try {
            context.contentResolver.query(
                collection,
                projection,
                null,
                null,
                "${MediaStore.MediaColumns.DATE_MODIFIED} ASC",
            )?.use { cursor ->
                val idCol = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns._ID)
                val bucketCol = cursor.getColumnIndex(MediaStore.MediaColumns.BUCKET_ID)
                val sizeCol = cursor.getColumnIndex(MediaStore.MediaColumns.SIZE)
                val modCol = cursor.getColumnIndex(MediaStore.MediaColumns.DATE_MODIFIED)
                while (cursor.moveToNext() && out.size < limit) {
                    val bucketId = if (bucketCol >= 0) cursor.getString(bucketCol) ?: "default" else "default"
                    if (selectedBuckets.isNotEmpty() && !selectedBuckets.contains(bucketId)) {
                        continue
                    }
                    val id = cursor.getLong(idCol)
                    val size = if (sizeCol >= 0) cursor.getLong(sizeCol) else 0L
                    val mod = if (modCol >= 0) cursor.getLong(modCol) else 0L
                    if (size <= 0L) continue
                    val uri = ContentUris.withAppendedId(collection, id)
                    if (db.isBackedUp("$accountPrefix$uri", size, mod)) {
                        continue
                    }
                    out.add(
                        LocalMediaCandidate(
                            uri = uri,
                            bucketId = bucketId,
                            sizeBytes = size,
                            modifiedSec = mod,
                        ),
                    )
                }
            }
        } catch (_: SecurityException) {
            // Permission revoked or unavailable
        }
    }
    return out
}
