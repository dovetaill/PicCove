package app.piccove.android.ui

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.outlined.AddPhotoAlternate
import androidx.compose.material.icons.outlined.Clear
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.FavoriteBorder
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.PlayCircle
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.piccove.android.data.AlbumItem
import app.piccove.android.data.PictureItem
import app.piccove.android.data.formatDurationMs
import coil3.compose.AsyncImage

private sealed interface PhotoGridCell {
    data class DateHeader(val label: String, val count: Int) : PhotoGridCell
    data class Media(val item: PictureItem, val flatIndex: Int) : PhotoGridCell
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun PhotosScreen(
    state: PicCoveUiState,
    onRefresh: () -> Unit,
    onLoadMore: () -> Unit,
    onSceneChange: (String?) -> Unit,
    onMediaChange: (String?) -> Unit,
    onToggleFavoriteOnly: () -> Unit,
    onSearchQueryChange: (String) -> Unit,
    onSearchSubmit: () -> Unit,
    onClearCollectionFilter: () -> Unit,
    onPhotoClick: (Int) -> Unit,
    onToggleSelect: (String) -> Unit,
    onClearSelection: () -> Unit,
    onUploadPicked: (List<Uri>) -> Unit,
    onBatchFavorite: (Boolean) -> Unit,
    onBatchVisibility: (Boolean) -> Unit,
    onBatchAddAlbum: (String) -> Unit,
    onBatchTrash: () -> Unit,
    onBatchShiftTime: (Int, Boolean) -> Unit,
    onBatchRename: (String) -> Unit,
) {
    val mediaPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickMultipleVisualMedia(24),
    ) { uris ->
        if (uris.isNotEmpty()) onUploadPicked(uris)
    }

    var showAlbumPicker by remember { mutableStateOf(false) }
    var showRenameDialog by remember { mutableStateOf(false) }
    var showShiftTimeDialog by remember { mutableStateOf(false) }
    var showBatchMore by remember { mutableStateOf(false) }

    val cells = remember(state.photos) {
        buildList {
            var lastDate = ""
            val countsByDate = state.photos.groupingBy { dateDayLabel(it) }.eachCount()
            state.photos.forEachIndexed { index, pic ->
                val day = dateDayLabel(pic)
                if (day != lastDate) {
                    lastDate = day
                    add(PhotoGridCell.DateHeader(day, countsByDate[day] ?: 0))
                }
                add(PhotoGridCell.Media(pic, index))
            }
        }
    }

    val activeCollectionTitle = state.activeAlbum?.let { "相册：${it.name}" }
        ?: state.activePerson?.let { "人物：${it.name ?: "未命名人物"}" }
        ?: state.activePlace?.let { "地点：${it.name}" }
        ?: state.activeAiCategory?.let { "智能分类：$it" }

    Box(modifier = Modifier.fillMaxSize()) {
        Column(modifier = Modifier.fillMaxSize()) {
            // Search & Refresh Header
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = state.searchQuery,
                    onValueChange = onSearchQueryChange,
                    placeholder = { Text("搜索文件名、人物、城市、AI 标签") },
                    leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
                    trailingIcon = {
                        if (state.searchQuery.isNotEmpty()) {
                            IconButton(onClick = {
                                onSearchQueryChange("")
                                onSearchSubmit()
                            }) {
                                Icon(Icons.Outlined.Clear, contentDescription = "清空搜索")
                            }
                        }
                    },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { onSearchSubmit() }),
                    modifier = Modifier.weight(1f),
                )
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "刷新")
                }
            }

            // Active Collection Banner
            if (activeCollectionTitle != null) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    AssistChip(
                        onClick = onClearCollectionFilter,
                        label = { Text("$activeCollectionTitle (${state.photosTotal})") },
                        trailingIcon = {
                            Icon(Icons.Outlined.Close, contentDescription = "清除筛选", modifier = Modifier.size(16.dp))
                        },
                    )
                }
            }

            // Unified Scene + Media + Favorite Filter Chips
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 14.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                FilterChip(
                    selected = state.sceneFilter == null,
                    onClick = { onSceneChange(null) },
                    label = { Text("全部空间") },
                )
                FilterChip(
                    selected = state.sceneFilter == "album",
                    onClick = { onSceneChange("album") },
                    label = { Text("家庭相册") },
                )
                FilterChip(
                    selected = state.sceneFilter == "hosting",
                    onClick = { onSceneChange("hosting") },
                    label = { Text("图床外链") },
                )
                FilterChip(
                    selected = state.mediaFilter == "image",
                    onClick = { onMediaChange(if (state.mediaFilter == "image") null else "image") },
                    label = { Text("仅图片") },
                )
                FilterChip(
                    selected = state.mediaFilter == "video",
                    onClick = { onMediaChange(if (state.mediaFilter == "video") null else "video") },
                    label = { Text("仅视频") },
                )
                FilterChip(
                    selected = state.favoriteOnly,
                    onClick = onToggleFavoriteOnly,
                    label = { Text("收藏") },
                )
            }

            // Selection Batch Toolbar
            if (state.selectedIds.isNotEmpty()) {
                Surface(
                    tonalElevation = 4.dp,
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            IconButton(onClick = onClearSelection) {
                                Icon(Icons.Outlined.Close, contentDescription = "取消多选")
                            }
                            Text(
                                text = "已选 ${state.selectedIds.size} 项",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                            )
                        }
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            IconButton(onClick = { onBatchFavorite(true) }) {
                                Icon(Icons.Outlined.FavoriteBorder, contentDescription = "批量收藏")
                            }
                            IconButton(onClick = { showAlbumPicker = true }) {
                                Icon(Icons.Outlined.FolderOpen, contentDescription = "加到相册")
                            }
                            IconButton(onClick = onBatchTrash) {
                                Icon(Icons.Outlined.DeleteOutline, contentDescription = "移入回收站")
                            }
                            Box {
                                IconButton(onClick = { showBatchMore = true }) {
                                    Icon(Icons.Outlined.MoreVert, contentDescription = "更多批量操作")
                                }
                                DropdownMenu(
                                    expanded = showBatchMore,
                                    onDismissRequest = { showBatchMore = false },
                                ) {
                                    DropdownMenuItem(
                                        text = { Text("设为私有保护") },
                                        onClick = {
                                            showBatchMore = false
                                            onBatchVisibility(false)
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("设为公开外链") },
                                        onClick = {
                                            showBatchMore = false
                                            onBatchVisibility(true)
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("批量偏移/清除拍摄时间") },
                                        onClick = {
                                            showBatchMore = false
                                            showShiftTimeDialog = true
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("按前缀批量重命名") },
                                        onClick = {
                                            showBatchMore = false
                                            showRenameDialog = true
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }

            if (state.photosLoading && state.photos.isEmpty()) {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator()
                }
            } else if (state.photos.isEmpty()) {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Text(
                            text = "当前筛选下暂无媒体",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        OutlinedButton(
                            onClick = {
                                mediaPicker.launch(
                                    PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo),
                                )
                            },
                        ) {
                            Text("上传照片或视频")
                        }
                    }
                }
            } else {
                LazyVerticalGrid(
                    columns = GridCells.Adaptive(minSize = 112.dp),
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    items(
                        count = cells.size,
                        key = { idx ->
                            when (val c = cells[idx]) {
                                is PhotoGridCell.DateHeader -> "hdr_${idx}_${c.label}"
                                is PhotoGridCell.Media -> c.item.id
                            }
                        },
                        span = { idx ->
                            when (cells[idx]) {
                                is PhotoGridCell.DateHeader -> GridItemSpan(maxLineSpan)
                                is PhotoGridCell.Media -> GridItemSpan(1)
                            }
                        },
                    ) { idx ->
                        when (val cell = cells[idx]) {
                            is PhotoGridCell.DateHeader -> {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(top = 10.dp, bottom = 4.dp, start = 4.dp, end = 4.dp),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = cell.label,
                                        style = MaterialTheme.typography.titleSmall,
                                        fontWeight = FontWeight.SemiBold,
                                    )
                                    Text(
                                        text = "${cell.count} 项",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }

                            is PhotoGridCell.Media -> {
                                val pic = cell.item
                                val selected = state.selectedIds.contains(pic.id)
                                val selectionMode = state.selectedIds.isNotEmpty()
                                Box(
                                    modifier = Modifier
                                        .aspectRatio(1f)
                                        .clip(RoundedCornerShape(8.dp))
                                        .background(MaterialTheme.colorScheme.surfaceVariant)
                                        .combinedClickable(
                                            onClick = {
                                                if (selectionMode) {
                                                    onToggleSelect(pic.id)
                                                } else {
                                                    onPhotoClick(cell.flatIndex)
                                                }
                                            },
                                            onLongClick = { onToggleSelect(pic.id) },
                                        ),
                                ) {
                                    AsyncImage(
                                        model = pic.cacheBusterThumbUrl,
                                        contentDescription = pic.originalName,
                                        contentScale = ContentScale.Crop,
                                        modifier = Modifier.fillMaxSize(),
                                    )

                                    if (pic.isVideo) {
                                        Row(
                                            modifier = Modifier
                                                .align(Alignment.BottomStart)
                                                .padding(6.dp)
                                                .background(
                                                    Color.Black.copy(alpha = 0.62f),
                                                    RoundedCornerShape(6.dp),
                                                )
                                                .padding(horizontal = 6.dp, vertical = 2.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(3.dp),
                                        ) {
                                            Icon(
                                                Icons.Outlined.PlayCircle,
                                                contentDescription = null,
                                                tint = Color.White,
                                                modifier = Modifier.size(13.dp),
                                            )
                                            val dur = formatDurationMs(pic.durationMs)
                                            if (dur.isNotEmpty()) {
                                                Text(
                                                    text = dur,
                                                    color = Color.White,
                                                    style = MaterialTheme.typography.labelSmall,
                                                )
                                            }
                                        }
                                    }

                                    Row(
                                        modifier = Modifier
                                            .align(Alignment.TopEnd)
                                            .padding(5.dp),
                                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        if (!pic.isPublic) {
                                            Icon(
                                                Icons.Outlined.Lock,
                                                contentDescription = "私有",
                                                tint = Color.White,
                                                modifier = Modifier
                                                    .size(18.dp)
                                                    .background(Color.Black.copy(alpha = 0.45f), CircleShape)
                                                    .padding(2.dp),
                                            )
                                        }
                                        if (pic.isFavorite) {
                                            Icon(
                                                Icons.Filled.Favorite,
                                                contentDescription = "已收藏",
                                                tint = Color(0xFFFF6B81),
                                                modifier = Modifier.size(18.dp),
                                            )
                                        }
                                    }

                                    if (selected) {
                                        Box(
                                            modifier = Modifier
                                                .fillMaxSize()
                                                .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.34f)),
                                            contentAlignment = Alignment.TopStart,
                                        ) {
                                            Icon(
                                                Icons.Filled.CheckCircle,
                                                contentDescription = "已选中",
                                                tint = Color.White,
                                                modifier = Modifier
                                                    .padding(6.dp)
                                                    .size(22.dp),
                                            )
                                        }
                                    }
                                }

                                if (cell.flatIndex >= state.photos.size - 6 && state.photosHasMore && !state.photosLoading) {
                                    LaunchedEffect(state.photos.size) {
                                        onLoadMore()
                                    }
                                }
                            }
                        }
                    }

                    item(span = { GridItemSpan(maxLineSpan) }) {
                        Spacer(modifier = Modifier.height(76.dp))
                    }
                }
            }
        }

        if (state.selectedIds.isEmpty()) {
            ExtendedFloatingActionButton(
                onClick = {
                    mediaPicker.launch(
                        PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo),
                    )
                },
                icon = { Icon(Icons.Outlined.AddPhotoAlternate, contentDescription = null) },
                text = { Text("上传") },
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(18.dp),
            )
        }
    }

    if (showAlbumPicker) {
        BatchAddToAlbumDialog(
            albums = state.albums,
            onDismiss = { showAlbumPicker = false },
            onConfirm = { albumId ->
                showAlbumPicker = false
                onBatchAddAlbum(albumId)
            },
        )
    }

    if (showRenameDialog) {
        var prefix by remember { mutableStateOf("旅行照片") }
        AlertDialog(
            onDismissRequest = { showRenameDialog = false },
            title = { Text("批量前缀重命名") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "将按拍摄时间顺序重命名为「前缀-01.jpg」格式，保留原扩展名。",
                        style = MaterialTheme.typography.bodySmall,
                    )
                    OutlinedTextField(
                        value = prefix,
                        onValueChange = { prefix = it },
                        label = { Text("文件名前缀") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            },
            confirmButton = {
                Button(
                    enabled = prefix.isNotBlank(),
                    onClick = {
                        showRenameDialog = false
                        onBatchRename(prefix.trim())
                    },
                ) {
                    Text("确认重命名")
                }
            },
            dismissButton = {
                TextButton(onClick = { showRenameDialog = false }) { Text("取消") }
            },
        )
    }

    if (showShiftTimeDialog) {
        var shiftText by remember { mutableStateOf("60") }
        AlertDialog(
            onDismissRequest = { showShiftTimeDialog = false },
            title = { Text("批量调整拍摄时间") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "输入分钟数偏移（如 60 表示延后 1 小时，-480 表示提前 8 小时），也可直接清除拍摄时间。",
                        style = MaterialTheme.typography.bodySmall,
                    )
                    OutlinedTextField(
                        value = shiftText,
                        onValueChange = { shiftText = it },
                        label = { Text("偏移分钟数 (±)") },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    TextButton(
                        onClick = {
                            showShiftTimeDialog = false
                            onBatchShiftTime(0, true)
                        },
                    ) {
                        Text("清除所选照片拍摄时间", color = MaterialTheme.colorScheme.error)
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        val mins = shiftText.trim().toIntOrNull()
                        if (mins != null) {
                            showShiftTimeDialog = false
                            onBatchShiftTime(mins, false)
                        }
                    },
                ) {
                    Text("应用偏移")
                }
            },
            dismissButton = {
                TextButton(onClick = { showShiftTimeDialog = false }) { Text("取消") }
            },
        )
    }
}

@Composable
private fun BatchAddToAlbumDialog(
    albums: List<AlbumItem>,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("追加到相册（不覆盖原有相册）") },
        text = {
            if (albums.isEmpty()) {
                Text("暂无自定义相册，请先在「相册」页创建。")
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    albums.take(12).forEach { album ->
                        TextButton(
                            onClick = { onConfirm(album.id) },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(
                                text = "${album.name} (${album.imageCount})",
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text("关闭") }
        },
    )
}

private fun dateDayLabel(item: PictureItem): String {
    val raw = item.takenAt?.takeIf { it.length >= 10 } ?: item.createdAt
    return if (raw.length >= 10) raw.substring(0, 10) else "未知日期"
}
