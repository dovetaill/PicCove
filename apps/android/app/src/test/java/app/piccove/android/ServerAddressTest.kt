package app.piccove.android

import app.piccove.android.data.PictureItem
import app.piccove.android.data.formatBytes
import app.piccove.android.data.formatDurationMs
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException

class ServerAddressTest {
    @Test
    fun acceptsOnlyExplicitOrigins() {
        assertEquals(
            "https://photos.example.com",
            ServerAddress.parse(" https://photos.example.com/ ", false),
        )
        assertEquals(
            "http://127.0.0.1:8080",
            ServerAddress.parse("http://127.0.0.1:8080", true),
        )
        for (bad in arrayOf(
            "http://photos.example.com",
            "https://u:p@photos.example.com",
            "https://photos.example.com/api",
            "https://photos.example.com?x=1",
            "https://photos.example.com:99999",
            "https://photos.example.com#x",
            "file:///tmp/a",
        )) {
            assertThrows(IllegalArgumentException::class.java) {
                ServerAddress.parse(bad, true)
            }
        }
        assertThrows(IllegalArgumentException::class.java) {
            ServerAddress.parse("http://127.0.0.1", false)
        }
    }

    @Test
    fun normalizesInternationalNamesAndValidatesPorts() {
        assertEquals(
            "https://xn--bcher-kva.example:8443",
            ServerAddress.parse("https://bücher.example:8443/", false),
        )
        assertEquals(
            "https://[2001:db8::2]",
            ServerAddress.parse("https://[2001:db8::2]", false),
        )
        assertEquals(
            "http://[::1]:8080",
            ServerAddress.parse("http://[::1]:8080", true),
        )
        assertThrows(IllegalArgumentException::class.java) {
            ServerAddress.parse("http://[::1]", false)
        }
        for (bad in arrayOf(
            "http://[::2]",
            "http://bücher.example",
            "https://例子..com",
            "https://坏_名.example",
            "https://user@例子.com",
            "https://例子.com:abc",
            "https://例子.com:",
            "https://例子.com:0",
            "https://:443",
            "https://::1",
            "https://[::1]/api",
        )) {
            assertThrows(bad, IllegalArgumentException::class.java) {
                ServerAddress.parse(bad, true)
            }
        }
    }

    @Test
    fun parsesQrPairAndConnectDeepLinks() {
        val code = "a1b2c3d4e5f60123456789abcdef0123456789abcdef0123"
        val pair = ServerAddress.parsePairUri(
            "piccove://pair?server=https%3A%2F%2Fimg.example.com%2F&code=$code",
            false,
        )
        assertEquals("https://img.example.com", pair.serverOrigin)
        assertEquals(code, pair.pairCode)

        val connectOnly = ServerAddress.parsePairUri(
            "piccove://connect?server=https%3A%2F%2Fimg.example.com",
            false,
        )
        assertEquals("https://img.example.com", connectOnly.serverOrigin)
        assertNull(connectOnly.pairCode)

        assertThrows(IllegalArgumentException::class.java) {
            ServerAddress.parsePairUri("https://img.example.com", false)
        }
        assertThrows(IllegalArgumentException::class.java) {
            ServerAddress.parsePairUri("piccove://pair?server=https%3A%2F%2Fimg.example.com&code=short", false)
        }
    }

    @Test
    fun formatsImageAndVideoLinksCorrectly() {
        assertEquals(
            "![cat](https://img.example.com/i/a.webp)",
            LinkFormatter.format(
                "https://img.example.com/i/a.webp",
                "https://img.example.com/t/a",
                "cat",
                false,
                "markdown",
            ),
        )
        assertEquals(
            "<video controls preload=\"metadata\" poster=\"https://img.example.com/t/v\" src=\"https://img.example.com/i/v.mp4\"></video>",
            LinkFormatter.format(
                "https://img.example.com/i/v.mp4",
                "https://img.example.com/t/v",
                "clip.mp4",
                true,
                "html",
            ),
        )
    }

    @Test
    fun boundedReadsRejectOverflow() {
        assertArrayEquals(
            byteArrayOf(1, 2),
            BoundedStreams.readLimited(ByteArrayInputStream(byteArrayOf(1, 2)), 2),
        )
        assertThrows(IOException::class.java) {
            BoundedStreams.readLimited(ByteArrayInputStream(byteArrayOf(1, 2, 3)), 2)
        }
    }

    @Test
    fun parsesMultiAlbumPictureAndFormattingHelpers() {
        val raw = JSONObject()
            .put("id", "img-1")
            .put("original_name", "family.mp4")
            .put("media_kind", "video")
            .put("duration_ms", 65_000L)
            .put("album_id", "alb-a")
            .put("album_ids", JSONArray(listOf("alb-a", "alb-b")))
        val parsed = PictureItem.fromJson(raw)
        assertTrue(parsed.isVideo)
        assertTrue(parsed.inAlbum("alb-a"))
        assertTrue(parsed.inAlbum("alb-b"))
        assertFalse(parsed.inAlbum("alb-c"))
        assertEquals("01:05", formatDurationMs(parsed.durationMs))
        assertEquals("2.0 MiB", formatBytes(2L * 1024L * 1024L))
    }
}
