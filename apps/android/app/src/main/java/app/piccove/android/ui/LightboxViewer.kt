package app.piccove.android.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.RotateRight
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.FavoriteBorder
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.media3.common.MediaItem
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.ui.PlayerView
import app.piccove.android.LinkFormatter
import app.piccove.android.data.AlbumItem
import app.piccove.android.data.PicCoveHttp
import app.piccove.android.data.PictureItem
import app.piccove.android.data.ShareRecord
import app.piccove.android.data.formatBytes
import coil3.compose.AsyncImage
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun LightboxViewer(
    photos: List<PictureItem>,
    initialIndex: Int,
    albums: List<AlbumItem>,
    activeAlbum: AlbumItem?,
    onClose: () -> Unit,
    onToggleFavorite: (PictureItem) -> Unit,
    onToggleVisibility: (PictureItem) -> Unit,
    onRotate: (PictureItem) -> Unit,
    onTrash: (PictureItem) -> Unit,
    onUpdateAlbums: (PictureItem, List<String>) -> Unit,
    onSetAlbumCover: (AlbumItem, String) -> Unit,
    onCreateShare: suspend (imageId: String, ttlHours: Int?, password: String?, allowDownload: Boolean) -> ShareRecord?,
    onCopiedMessage: (String) -> Unit,
) {
    if (photos.isEmpty()) {
        onClose()
        return
    }
    val safeStart = initialIndex.coerceIn(0, photos.lastIndex)
    val pagerState = rememberPagerState(initialPage = safeStart, pageCount = { photos.size })
    val current = photos[pagerState.currentPage.coerceIn(0, photos.lastIndex)]
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var showInfoSheet by remember { mutableStateOf(false) }
    var showShareDialog by remember { mutableStateOf(false) }
    var createdShare by remember { mutableStateOf<ShareRecord?>(null) }

    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black),
        ) {
            HorizontalPager(
                state = pagerState,
                modifier = Modifier.fillMaxSize(),
            ) { page ->
                val item = photos[page]
                if (item.isVideo) {
                    AuthenticatedVideoPlayer(
                        videoUrl = item.url,
                        isActive = pagerState.currentPage == page,
                    )
                } else {
                    ZoomableImagePage(item = item)
                }
            }

            // Top Bar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(Color.Black.copy(alpha = 0.45f))
                    .statusBarsPadding()
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = onClose) {
                    Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = "返回", tint = Color.White)
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = current.originalName,
                        color = Color.White,
                        style = MaterialTheme.typography.titleSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = "${current.width}×${current.height} · ${formatBytes(current.sizeBytes)}",
                        color = Color.White.copy(alpha = 0.75f),
                        style = MaterialTheme.typography.labelSmall,
                    )
                }
                IconButton(onClick = { onToggleVisibility(current) }) {
                    Icon(
                        imageVector = if (current.isPublic) Icons.Outlined.Public else Icons.Outlined.Lock,
                        contentDescription = "切换公开/私有",
                        tint = Color.White,
                    )
                }
                IconButton(onClick = { showInfoSheet = true }) {
                    Icon(Icons.Outlined.Info, contentDescription = "详情与多相册", tint = Color.White)
                }
            }

            // Bottom Action Bar
            Row(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .background(Color.Black.copy(alpha = 0.55f))
                    .navigationBarsPadding()
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.SpaceEvenly,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = { onToggleFavorite(current) }) {
                    Icon(
                        imageVector = if (current.isFavorite) Icons.Filled.Favorite else Icons.Outlined.FavoriteBorder,
                        contentDescription = "收藏",
                        tint = if (current.isFavorite) Color(0xFFFF6B81) else Color.White,
                    )
                }
                if (!current.isVideo) {
                    IconButton(onClick = { onRotate(current) }) {
                        Icon(Icons.AutoMirrored.Outlined.RotateRight, contentDescription = "顺时针旋转 90°", tint = Color.White)
                    }
                }
                IconButton(
                    onClick = {
                        if (current.isPublic) {
                            copyToClipboard(context, "直链 URL", current.url)
                            onCopiedMessage("已复制公开外链 URL")
                        } else {
                            showShareDialog = true
                        }
                    },
                ) {
                    Icon(Icons.Outlined.ContentCopy, contentDescription = "复制外链", tint = Color.White)
                }
                IconButton(onClick = { showShareDialog = true }) {
                    Icon(Icons.Outlined.Share, contentDescription = "创建受控私密分享", tint = Color.White)
                }
                IconButton(onClick = { onTrash(current) }) {
                    Icon(Icons.Outlined.DeleteOutline, contentDescription = "移入回收站", tint = Color(0xFFFF8A80))
                }
            }
        }
    }

    if (showInfoSheet) {
        var draftAlbums by remember(current.id, current.albumIds) {
            mutableStateOf(current.albumIds.toSet())
        }
        ModalBottomSheet(onDismissRequest = { showInfoSheet = false }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Text(
                    text = "媒体详情与多相册管理",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    text = buildString {
                        append("文件名：${current.originalName}\n")
                        append("分辨率：${current.width} × ${current.height} (${formatBytes(current.sizeBytes)})\n")
                        append("时间：${current.takenAt ?: current.createdAt}\n")
                        if (!current.locationName.isNullOrBlank()) {
                            append("地点：${current.locationName}")
                        }
                    },
                    style = MaterialTheme.typography.bodySmall,
                )

                current.exif?.let { exif ->
                    val cam = listOfNotNull(exif.make, exif.model, exif.lensModel).joinToString(" · ")
                    val exposure = listOfNotNull(
                        exif.focalLength?.let { "${it}mm" },
                        exif.fNumber?.let { "f/$it" },
                        exif.exposureTime,
                        exif.iso?.let { "ISO $it" },
                    ).joinToString(" · ")
                    if (cam.isNotBlank() || exposure.isNotBlank()) {
                        Text(
                            text = "EXIF：$cam  $exposure",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }

                if (current.isPublic) {
                    HorizontalDivider()
                    Text("一键复制图床格式（自动适配图片/视频标签）", fontWeight = FontWeight.SemiBold)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        listOf("url" to "URL", "markdown" to "Markdown", "html" to "HTML", "bbcode" to "BBCode")
                            .forEach { (kind, label) ->
                                AssistChip(
                                    onClick = {
                                        val formatted = LinkFormatter.format(
                                            url = current.url,
                                            thumbnailUrl = current.thumbnailUrl,
                                            originalName = current.originalName,
                                            isVideo = current.isVideo,
                                            kind = kind,
                                        )
                                        copyToClipboard(context, label, formatted)
                                        onCopiedMessage("已复制 $label 代码")
                                    },
                                    label = { Text("复制 $label") },
                                )
                            }
                    }
                }

                if (activeAlbum != null && current.inAlbum(activeAlbum.id)) {
                    OutlinedButton(
                        onClick = {
                            onSetAlbumCover(activeAlbum, current.id)
                            showInfoSheet = false
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("设为当前相册「${activeAlbum.name}」封面")
                    }
                }

                if (albums.isNotEmpty()) {
                    HorizontalDivider()
                    Text("所属相册（多选保存，不清空其它相册）", fontWeight = FontWeight.SemiBold)
                    albums.forEach { album ->
                        val checked = draftAlbums.contains(album.id)
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(
                                checked = checked,
                                onCheckedChange = { isChecked ->
                                    draftAlbums = if (isChecked) draftAlbums + album.id else draftAlbums - album.id
                                },
                            )
                            Text(album.name, modifier = Modifier.weight(1f))
                        }
                    }
                    Button(
                        onClick = {
                            onUpdateAlbums(current, draftAlbums.toList())
                            showInfoSheet = false
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("保存相册归属")
                    }
                }

                Spacer(Modifier.height(24.dp))
            }
        }
    }

    if (showShareDialog) {
        ShareCreatorDialog(
            title = "私密分享「${current.originalName}」",
            onDismiss = { showShareDialog = false },
            onCreate = { ttlHours, password, allowDownload ->
                scope.launch {
                    val created = onCreateShare(current.id, ttlHours, password, allowDownload)
                    showShareDialog = false
                    if (created != null) createdShare = created
                }
            },
        )
    }

    createdShare?.let { rec ->
        ShareResultQrDialog(
            record = rec,
            onDismiss = { createdShare = null },
        )
    }
}

@Composable
private fun ZoomableImagePage(item: PictureItem) {
    var scale by remember(item.id) { mutableFloatStateOf(1f) }
    var offset by remember(item.id) { mutableStateOf(Offset.Zero) }
    val transformState = rememberTransformableState { zoomChange, panChange, _ ->
        val nextScale = (scale * zoomChange).coerceIn(1f, 4.5f)
        scale = nextScale
        offset = if (nextScale <= 1.02f) {
            Offset.Zero
        } else {
            offset + panChange
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .pointerInput(item.id) {
                detectTapGestures(
                    onDoubleTap = {
                        if (scale > 1.05f) {
                            scale = 1f
                            offset = Offset.Zero
                        } else {
                            scale = 2.5f
                        }
                    },
                )
            }
            .let { base ->
                if (scale > 1.01f) base.transformable(transformState) else base
            },
        contentAlignment = Alignment.Center,
    ) {
        AsyncImage(
            model = item.cacheBusterUrl,
            contentDescription = item.originalName,
            contentScale = ContentScale.Fit,
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer {
                    scaleX = scale
                    scaleY = scale
                    translationX = offset.x
                    translationY = offset.y
                },
        )
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@Composable
private fun AuthenticatedVideoPlayer(
    videoUrl: String,
    isActive: Boolean,
) {
    val context = LocalContext.current
    val player = remember(videoUrl) {
        val dataSourceFactory = OkHttpDataSource.Factory(PicCoveHttp.mediaClient)
        ExoPlayer.Builder(context)
            .setMediaSourceFactory(DefaultMediaSourceFactory(dataSourceFactory))
            .build()
            .apply {
                setMediaItem(MediaItem.fromUri(videoUrl))
                prepare()
            }
    }

    LaunchedEffect(isActive) {
        if (!isActive && player.isPlaying) {
            player.pause()
        }
    }

    DisposableEffect(player) {
        onDispose {
            player.release()
        }
    }

    AndroidView(
        factory = { ctx ->
            PlayerView(ctx).apply {
                this.player = player
                useController = true
            }
        },
        update = { view ->
            if (view.player !== player) {
                view.player = player
            }
        },
        modifier = Modifier
            .fillMaxSize()
            .padding(vertical = 64.dp),
    )
}

@Composable
fun ShareCreatorDialog(
    title: String,
    onDismiss: () -> Unit,
    onCreate: (ttlHours: Int?, password: String?, allowDownload: Boolean) -> Unit,
) {
    var selectedHours by remember { mutableStateOf<Int?>(168) }
    var password by remember { mutableStateOf("") }
    var allowDownload by remember { mutableStateOf(true) }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("有效期", style = MaterialTheme.typography.labelLarge)
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    listOf(24 to "24小时", 168 to "7天", 720 to "30天", null to "永久").forEach { (hrs, label) ->
                        FilterChip(
                            selected = selectedHours == hrs,
                            onClick = { selectedHours = hrs },
                            label = { Text(label) },
                        )
                    }
                }
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text("提取密码（4-32 位，留空为免密）") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("允许访客下载原图/打包")
                    Switch(checked = allowDownload, onCheckedChange = { allowDownload = it })
                }
            }
        },
        confirmButton = {
            Button(
                enabled = password.isBlank() || password.trim().length in 4..32,
                onClick = { onCreate(selectedHours, password.trim().ifBlank { null }, allowDownload) },
            ) {
                Text("生成分享链接")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("取消") }
        },
    )
}

@Composable
fun ShareResultQrDialog(
    record: ShareRecord,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val qrBitmap = remember(record.url) { generateQrBitmap(record.url, 520) }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("分享链接已就绪") },
        text = {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                if (qrBitmap != null) {
                    Image(
                        bitmap = qrBitmap.asImageBitmap(),
                        contentDescription = "分享二维码",
                        modifier = Modifier.size(200.dp),
                    )
                }
                Text(
                    text = record.url,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    copyToClipboard(context, "图湾分享链接", record.url)
                    onDismiss()
                },
            ) {
                Text("复制链接")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("关闭") }
        },
    )
}

fun copyToClipboard(context: Context, label: String, value: String) {
    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    cm.setPrimaryClip(ClipData.newPlainText(label, value))
}
