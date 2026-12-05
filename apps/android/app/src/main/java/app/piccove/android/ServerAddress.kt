package app.piccove.android

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.IDN
import java.net.URI
import java.net.URLDecoder
import java.nio.charset.StandardCharsets

data class PairPayload(
    val serverOrigin: String,
    val pairCode: String?,
)

object ServerAddress {
    private const val ERROR_MESSAGE = "请输入 HTTPS 网站地址，不含路径、账号或参数"

    @JvmStatic
    fun parse(text: String, debug: Boolean): String {
        try {
            val input = URI(text.trim())
            var authority = input.rawAuthority
            val rawPath = input.rawPath ?: ""
            if (authority == null ||
                authority.contains("@") ||
                authority.endsWith(":") ||
                input.rawQuery != null ||
                input.rawFragment != null ||
                !(rawPath.isEmpty() || rawPath == "/")
            ) {
                throw IllegalArgumentException()
            }
            if (!authority.startsWith("[")) {
                val portIdx = authority.indexOf(':')
                val name = if (portIdx < 0) authority else authority.substring(0, portIdx)
                if (name.isEmpty()) throw IllegalArgumentException()
                val asciiHost = IDN.toASCII(name, IDN.USE_STD3_ASCII_RULES)
                if (asciiHost.isEmpty() || asciiHost.contains("..")) throw IllegalArgumentException()
                authority = asciiHost + if (portIdx < 0) "" else authority.substring(portIdx)
            }
            val scheme = input.scheme?.lowercase() ?: throw IllegalArgumentException()
            val uri = URI("$scheme://$authority").parseServerAuthority()
            val host = uri.host ?: throw IllegalArgumentException()
            val local = host == "127.0.0.1" ||
                host.equals("localhost", ignoreCase = true) ||
                host == "10.0.2.2" ||
                host == "[::1]"
            if (uri.port == 0 ||
                uri.port > 65535 ||
                !(scheme == "https" || (debug && local && scheme == "http"))
            ) {
                throw IllegalArgumentException()
            }
            return "$scheme://${uri.rawAuthority}"
        } catch (_: Exception) {
            throw IllegalArgumentException(ERROR_MESSAGE)
        }
    }

    @JvmStatic
    fun parsePairUri(raw: String, debug: Boolean): PairPayload {
        val trimmed = raw.trim()
        val uri = try {
            URI(trimmed)
        } catch (_: Exception) {
            throw IllegalArgumentException("无效的图湾配对二维码")
        }
        val scheme = uri.scheme?.lowercase()
        val host = uri.host?.lowercase()
        if (scheme != "piccove" || (host != "pair" && host != "connect")) {
            throw IllegalArgumentException("不是有效的图湾客户端配对码")
        }
        val params = mutableMapOf<String, String>()
        val rawQuery = uri.rawQuery ?: ""
        for (pair in rawQuery.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val k = if (eq < 0) pair else pair.substring(0, eq)
            val v = if (eq < 0) "" else pair.substring(eq + 1)
            params[URLDecoder.decode(k, StandardCharsets.UTF_8.name())] =
                URLDecoder.decode(v, StandardCharsets.UTF_8.name())
        }
        val server = params["server"]?.takeIf { it.isNotBlank() }
            ?: throw IllegalArgumentException("配对二维码缺少服务器地址")
        val normalizedServer = parse(server, debug)
        val code = if (host == "pair") {
            val c = params["code"]?.trim()?.lowercase()
                ?: throw IllegalArgumentException("配对二维码缺少一次性配对码")
            if (c.length < 32 || !c.all { it in '0'..'9' || it in 'a'..'f' }) {
                throw IllegalArgumentException("配对码格式无效")
            }
            c
        } else {
            null
        }
        return PairPayload(serverOrigin = normalizedServer, pairCode = code)
    }
}

object BoundedStreams {
    @JvmStatic
    @Throws(IOException::class)
    fun readLimited(input: InputStream, maxBytes: Int): ByteArray {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            total += n
            if (total > maxBytes) {
                throw IOException("响应大小超出安全上限 ($maxBytes bytes)")
            }
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }
}

object LinkFormatter {
    fun format(
        url: String,
        thumbnailUrl: String,
        originalName: String,
        isVideo: Boolean,
        kind: String,
    ): String {
        return when (kind) {
            "markdown" -> {
                val alt = originalName.replace('\r', ' ').replace('\n', ' ')
                    .replace("\\", "\\\\")
                    .replace("[", "\\[")
                    .replace("]", "\\]")
                val escapedUrl = escapeMarkdownUrl(url)
                if (isVideo) "[▶ $alt]($escapedUrl)" else "![$alt]($escapedUrl)"
            }
            "html" -> {
                if (isVideo) {
                    val posterAttr = if (thumbnailUrl.isNotBlank()) {
                        " poster=\"${escapeHtml(thumbnailUrl)}\""
                    } else {
                        ""
                    }
                    "<video controls preload=\"metadata\"$posterAttr src=\"${escapeHtml(url)}\"></video>"
                } else {
                    "<img src=\"${escapeHtml(url)}\" alt=\"${escapeHtml(originalName)}\" />"
                }
            }
            "bbcode" -> {
                val escaped = url.replace("[", "%5B").replace("]", "%5D")
                if (isVideo) "[url=$escaped]$originalName[/url]" else "[img]$escaped[/img]"
            }
            else -> url
        }
    }

    private fun escapeMarkdownUrl(value: String): String = buildString(value.length) {
        for (ch in value) {
            when (ch) {
                ' ' -> append("%20")
                '(' -> append("%28")
                ')' -> append("%29")
                '\\' -> append("%5C")
                '<' -> append("%3C")
                '>' -> append("%3E")
                else -> append(ch)
            }
        }
    }

    private fun escapeHtml(value: String): String = buildString(value.length) {
        for (ch in value) {
            when (ch) {
                '&' -> append("&amp;")
                '<' -> append("&lt;")
                '>' -> append("&gt;")
                '"' -> append("&quot;")
                '\'' -> append("&#39;")
                else -> append(ch)
            }
        }
    }
}
