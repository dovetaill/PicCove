package app.piccove.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.PersonOutline
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.piccove.android.data.AlbumItem
import app.piccove.android.data.PersonClusterItem
import app.piccove.android.data.PlaceBucketItem
import app.piccove.android.data.ShareRecord
import coil3.compose.AsyncImage
import kotlinx.coroutines.launch

@Composable
fun AlbumsScreen(
    state: PicCoveUiState,
    imageThumbUrl: (String) -> String,
    faceThumbUrl: (String) -> String,
    onOpenAlbum: (AlbumItem) -> Unit,
    onOpenPerson: (PersonClusterItem) -> Unit,
    onOpenPlace: (PlaceBucketItem) -> Unit,
    onOpenAiCategory: (String) -> Unit,
    onCreateAlbum: (String, String, String?) -> Unit,
    onDeleteAlbum: (AlbumItem) -> Unit,
    onRenameOrHidePerson: (personId: String, name: String?, includeName: Boolean, hidden: Boolean?) -> Unit,
    onLoadHiddenPeople: () -> Unit,
    onCreateAlbumShare: suspend (albumId: String, ttlHours: Int?, password: String?, allowDownload: Boolean) -> ShareRecord?,
) {
    var showCreateDialog by remember { mutableStateOf(false) }
    var editingPerson by remember { mutableStateOf<PersonClusterItem?>(null) }
    var showHiddenDrawer by remember { mutableStateOf(false) }
    var sharingAlbum by remember { mutableStateOf<AlbumItem?>(null) }
    var createdShare by remember { mutableStateOf<ShareRecord?>(null) }
    val scope = rememberCoroutineScope()

    Box(modifier = Modifier.fillMaxSize()) {
        LazyColumn(
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
            modifier = Modifier.fillMaxSize(),
        ) {
            // People Clusters Header (always keep hidden-restore entry reachable)
            item {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "人物面孔",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.Bold,
                    )
                    TextButton(
                        onClick = {
                            onLoadHiddenPeople()
                            showHiddenDrawer = true
                        },
                    ) {
                        Icon(Icons.Outlined.VisibilityOff, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("管理已隐藏")
                    }
                }
                if (state.people.isNotEmpty()) {
                    LazyRow(
                        horizontalArrangement = Arrangement.spacedBy(14.dp),
                        modifier = Modifier.padding(top = 8.dp),
                    ) {
                        items(state.people, key = { it.id }) { person ->
                            Column(
                                horizontalAlignment = Alignment.CenterHorizontally,
                                modifier = Modifier
                                    .width(78.dp)
                                    .clickable { onOpenPerson(person) },
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(64.dp)
                                        .clip(CircleShape)
                                        .background(MaterialTheme.colorScheme.surfaceVariant),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    if (person.coverFaceId != null) {
                                        AsyncImage(
                                            model = faceThumbUrl(person.coverFaceId),
                                            contentDescription = person.name,
                                            contentScale = ContentScale.Crop,
                                            modifier = Modifier.fillMaxSize(),
                                        )
                                    } else {
                                        Icon(Icons.Outlined.PersonOutline, contentDescription = null)
                                    }
                                }
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        text = person.name ?: "未命名",
                                        style = MaterialTheme.typography.labelMedium,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f, fill = false),
                                    )
                                    IconButton(
                                        onClick = { editingPerson = person },
                                        modifier = Modifier.size(20.dp),
                                    ) {
                                        Icon(
                                            Icons.Outlined.Edit,
                                            contentDescription = "编辑人物",
                                            modifier = Modifier.size(13.dp),
                                        )
                                    }
                                }
                                Text(
                                    text = "${person.imageCount} 张",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
            }

            // Places & AI Smart Categories
            if (state.smartSummary.cities.isNotEmpty() || state.smartSummary.categories.isNotEmpty()) {
                item {
                    Text(
                        text = "智能足迹与分类",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.Bold,
                    )
                    LazyRow(
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.padding(top = 8.dp),
                    ) {
                        items(state.smartSummary.cities, key = { "city_${it.placePath ?: it.name}" }) { city ->
                            SmartBucketCard(
                                title = city.name,
                                subtitle = "地点 · ${city.count}",
                                coverUrl = city.coverId?.let(imageThumbUrl),
                                onClick = { onOpenPlace(city) },
                            )
                        }
                        items(state.smartSummary.categories, key = { "cat_${it.category}" }) { cat ->
                            SmartBucketCard(
                                title = cat.category,
                                subtitle = "AI 识别 · ${cat.count}",
                                coverUrl = cat.coverId?.let(imageThumbUrl),
                                onClick = { onOpenAiCategory(cat.category) },
                            )
                        }
                    }
                }
            }

            // Custom Albums Header
            item {
                Text(
                    text = "我的相册 (${state.albums.size})",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold,
                )
            }

            if (state.albums.isEmpty()) {
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(20.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text("还没有创建相册", fontWeight = FontWeight.SemiBold)
                            Text(
                                text = "支持多层级嵌套、自定义封面以及带密码与过期时间的相册私密分享链接。",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            OutlinedButton(onClick = { showCreateDialog = true }) {
                                Text("新建第一个相册")
                            }
                        }
                    }
                }
            } else {
                items(state.albums, key = { it.id }) { album ->
                    Card(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onOpenAlbum(album) },
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(64.dp)
                                    .clip(RoundedCornerShape(10.dp))
                                    .background(MaterialTheme.colorScheme.surfaceVariant),
                                contentAlignment = Alignment.Center,
                            ) {
                                if (album.coverId != null) {
                                    AsyncImage(
                                        model = imageThumbUrl(album.coverId),
                                        contentDescription = album.name,
                                        contentScale = ContentScale.Crop,
                                        modifier = Modifier.fillMaxSize(),
                                    )
                                } else {
                                    Icon(Icons.Outlined.Folder, contentDescription = null)
                                }
                            }
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = album.name,
                                    style = MaterialTheme.typography.titleMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = buildString {
                                        append("${album.imageCount} 项媒体")
                                        if (!album.description.isNullOrBlank()) {
                                            append(" · ")
                                            append(album.description)
                                        }
                                    },
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            IconButton(onClick = { sharingAlbum = album }) {
                                Icon(Icons.Outlined.Share, contentDescription = "分享相册")
                            }
                            IconButton(onClick = { onDeleteAlbum(album) }) {
                                Icon(
                                    Icons.Outlined.DeleteOutline,
                                    contentDescription = "删除相册",
                                    tint = MaterialTheme.colorScheme.error,
                                )
                            }
                        }
                    }
                }
            }

            item { Spacer(Modifier.height(76.dp)) }
        }

        FloatingActionButton(
            onClick = { showCreateDialog = true },
            modifier = Modifier
                .align(Alignment.BottomEnd)
                .padding(18.dp),
        ) {
            Icon(Icons.Outlined.Add, contentDescription = "新建相册")
        }
    }

    if (showCreateDialog) {
        var name by remember { mutableStateOf("") }
        var desc by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { showCreateDialog = false },
            title = { Text("新建相册") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(
                        value = name,
                        onValueChange = { name = it },
                        label = { Text("相册名称") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = desc,
                        onValueChange = { desc = it },
                        label = { Text("相册简介（选填）") },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            },
            confirmButton = {
                Button(
                    enabled = name.isNotBlank(),
                    onClick = {
                        showCreateDialog = false
                        onCreateAlbum(name, desc, null)
                    },
                ) {
                    Text("创建")
                }
            },
            dismissButton = {
                TextButton(onClick = { showCreateDialog = false }) { Text("取消") }
            },
        )
    }

    editingPerson?.let { target ->
        var newName by remember(target.id) { mutableStateOf(target.name ?: "") }
        AlertDialog(
            onDismissRequest = { editingPerson = null },
            title = { Text("编辑人物面孔") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(
                        value = newName,
                        onValueChange = { newName = it },
                        label = { Text("人物姓名") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    TextButton(
                        onClick = {
                            editingPerson = null
                            onRenameOrHidePerson(target.id, null, false, true)
                        },
                    ) {
                        Text("隐藏该人物（可随时在右上角「管理已隐藏」恢复）", color = MaterialTheme.colorScheme.error)
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        editingPerson = null
                        onRenameOrHidePerson(target.id, newName, true, null)
                    },
                ) {
                    Text("保存姓名")
                }
            },
            dismissButton = {
                TextButton(onClick = { editingPerson = null }) { Text("取消") }
            },
        )
    }

    if (showHiddenDrawer) {
        AlertDialog(
            onDismissRequest = { showHiddenDrawer = false },
            title = { Text("已隐藏的人物") },
            text = {
                if (state.hiddenPeople.isEmpty()) {
                    Text("当前没有已隐藏的人物聚类。")
                } else {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        state.hiddenPeople.forEach { hidden ->
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text("${hidden.name ?: "未命名"} (${hidden.imageCount} 张)")
                                TextButton(
                                    onClick = {
                                        onRenameOrHidePerson(hidden.id, null, false, false)
                                    },
                                ) {
                                    Text("恢复显示")
                                }
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { showHiddenDrawer = false }) { Text("关闭") }
            },
        )
    }

    sharingAlbum?.let { album ->
        ShareCreatorDialog(
            title = "分享相册「${album.name}」",
            onDismiss = { sharingAlbum = null },
            onCreate = { ttlHours, password, allowDownload ->
                scope.launch {
                    val rec = onCreateAlbumShare(album.id, ttlHours, password, allowDownload)
                    sharingAlbum = null
                    if (rec != null) createdShare = rec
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
private fun SmartBucketCard(
    title: String,
    subtitle: String,
    coverUrl: String?,
    onClick: () -> Unit,
) {
    Card(
        modifier = Modifier
            .width(132.dp)
            .clickable(onClick = onClick),
    ) {
        Column {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(82.dp)
                    .background(MaterialTheme.colorScheme.surfaceVariant),
            ) {
                if (coverUrl != null) {
                    AsyncImage(
                        model = coverUrl,
                        contentDescription = title,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
            Column(modifier = Modifier.padding(10.dp)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}
