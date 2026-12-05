package app.piccove.android.data

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper

class BackupDatabase(context: Context) :
    SQLiteOpenHelper(context.applicationContext, DB_NAME, null, DB_VERSION) {

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS backed_up_media (
                media_key TEXT PRIMARY KEY,
                size_bytes INTEGER NOT NULL,
                modified_sec INTEGER NOT NULL,
                uploaded_at INTEGER NOT NULL
            )
            """.trimIndent(),
        )
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        onCreate(db)
    }

    fun isBackedUp(mediaKey: String, sizeBytes: Long, modifiedSec: Long): Boolean {
        readableDatabase.rawQuery(
            "SELECT size_bytes, modified_sec FROM backed_up_media WHERE media_key = ?",
            arrayOf(mediaKey),
        ).use { cursor ->
            if (!cursor.moveToFirst()) return false
            return cursor.getLong(0) == sizeBytes && cursor.getLong(1) == modifiedSec
        }
    }

    fun markBackedUp(mediaKey: String, sizeBytes: Long, modifiedSec: Long) {
        val values = ContentValues().apply {
            put("media_key", mediaKey)
            put("size_bytes", sizeBytes)
            put("modified_sec", modifiedSec)
            put("uploaded_at", System.currentTimeMillis() / 1000L)
        }
        writableDatabase.insertWithOnConflict(
            "backed_up_media",
            null,
            values,
            SQLiteDatabase.CONFLICT_REPLACE,
        )
    }

    fun backedUpCount(): Int {
        readableDatabase.rawQuery("SELECT COUNT(*) FROM backed_up_media", null).use { cursor ->
            return if (cursor.moveToFirst()) cursor.getInt(0) else 0
        }
    }

    companion object {
        private const val DB_NAME = "piccove_backup.db"
        private const val DB_VERSION = 1
    }
}
