package app.piccove.android.ui

import android.Manifest
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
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
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Logout
import androidx.compose.material.icons.outlined.Backup
import androidx.compose.material.icons.outlined.CleaningServices
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.DeleteForever
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.QrCode2
import androidx.compose.material.icons.outlined.RestoreFromTrash
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.Checkbox
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.piccove.android.data.AutoBackupConfig
import app.piccove.android.data.ShareRecord
import app.piccove.android.data.formatBytes
import coil3.compose.AsyncImage

@Composable
fun BackupScreen(
    state: PicCoveUiState,
    onUpdateConfig: (AutoBackupConfig) -> Unit,
    onTriggerBackupNow: () -> Unit,
    onRefreshLocalFolders: () -> Unit,
    onClearFinishedQueue: () -> Unit,
    onCopiedMessage: (String) -> Unit,
) {
    val context = LocalContext.current
    val cfg = state.autoBackup
    var showBucketDialog by remember { mutableStateOf(false) }
    var showTargetAlbumDialog by remember { mutableStateOf(false) }

    val permissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestMultiplePermissions(),
    ) {
        onRefreshLocalFolders()
    }

    fun requestMediaPermissions() {
        val perms = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            arrayOf(
                Manifest.permission.READ_MEDIA_IMAGES,
                Manifest.permission.READ_MEDIA_VIDEO,
            )
        } else {
            arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
        }
        permissionLauncher.launch(perms)
    }

    LazyColumn(
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
        modifier = Modifier.fillMaxSize(),
    ) {
        // Auto-Backup Card
        item {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                Icons.Outlined.Backup,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                            )
                            Column {
                                Text("手机相册自动备份", fontWeight = FontWeight.Bold)
                                Text(
                                    text = "单向安全上云 · 已记录 ${state.backedUpCount} 项",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        Switch(
                            checked = cfg.enabled,
                            onCheckedChange = { enabled ->
                                if (enabled) requestMediaPermissions()
                                onUpdateConfig(cfg.copy(enabled = enabled))
                            },
                        )
                    }

                    if (!cfg.lastRunSummary.isNullOrBlank()) {
                        Text(
                            text = "最近同步：${cfg.lastRunSummary}",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }

                    HorizontalDivider()

                    BackupToggleRow(
                        title = "仅在 Wi-Fi（非计费网络）下备份",
                        checked = cfg.wifiOnly,
                        onChange = { onUpdateConfig(cfg.copy(wifiOnly = it)) },
                    )
                    BackupToggleRow(
                        title = "仅在充电时执行后台定期备份",
                        checked = cfg.chargingOnly,
                        onChange = { onUpdateConfig(cfg.copy(chargingOnly = it)) },
                    )
                    BackupToggleRow(
                        title = "同时备份手机视频",
                        checked = cfg.includeVideos,
                        onChange = {
                            onUpdateConfig(cfg.copy(includeVideos = it))
                            onRefreshLocalFolders()
                        },
                    )
                    BackupToggleRow(
                        title = "备份后默认设为私有（防公开外链）",
                        checked = cfg.isPrivate,
                        onChange = { onUpdateConfig(cfg.copy(isPrivate = it)) },
                    )
                    BackupToggleRow(
                        title = "上传时抹除 GPS 与相机隐私元数据",
                        checked = cfg.stripMetadata,
                        onChange = { onUpdateConfig(cfg.copy(stripMetadata = it)) },
                    )

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = {
                                requestMediaPermissions()
                                showBucketDialog = true
                            },
                            modifier = Modifier.weight(1f),
                        ) {
                            val label = if (cfg.selectedBuckets.isEmpty()) {
                                "备份目录：全部"
                            } else {
                                "备份目录：${cfg.selectedBuckets.size} 个"
                            }
                            Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        OutlinedButton(
                            onClick = { showTargetAlbumDialog = true },
                            modifier = Modifier.weight(1f),
                        ) {
                            val albumName = state.albums.find { it.id == cfg.targetAlbumId }?.name ?: "默认图库"
                            Text("目标：$albumName", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }

                    Button(
                        onClick = {
                            requestMediaPermissions()
                            onTriggerBackupNow()
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("立即扫描并增量备份一次")
                    }
                }
            }
        }

        // Active & Recent Upload Queue
        item {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "实时上传队列 (${state.uploadQueue.size})",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold,
                )
                if (state.uploadQueue.isNotEmpty()) {
                    TextButton(onClick = onClearFinishedQueue) {
                        Icon(Icons.Outlined.CleaningServices, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("清除已完成")
                    }
                }
            }
        }

        if (state.uploadQueue.isEmpty()) {
            item {
                Text(
                    text = "可从「照片」页右下角上传，或直接在系统相册、微信、文件管理器点击「分享 → 图湾」一键上传并复制外链。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        } else {
            items(state.uploadQueue, key = { it.localId }) { q ->
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = q.name,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            Text(
                                text = q.status,
                                style = MaterialTheme.typography.labelSmall,
                                color = if (q.error != null) {
                                    MaterialTheme.colorScheme.error
                                } else {
                                    MaterialTheme.colorScheme.primary
                                },
                            )
                        }
                        LinearProgressIndicator(
                            progress = { (q.progress.coerceIn(0, 100)) / 100f },
                            modifier = Modifier.fillMaxWidth(),
                        )
                        if (q.error != null) {
                            Text(
                                text = q.error,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.error,
                            )
                        }
                        q.result?.takeIf { it.isPublic }?.let { pic ->
                            Row(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth()) {
                                TextButton(
                                    onClick = {
                                        copyToClipboard(context, "直链 URL", pic.url)
                                        onCopiedMessage("已复制直链 URL")
                                    },
                                ) {
                                    Icon(Icons.Outlined.ContentCopy, contentDescription = null, modifier = Modifier.size(15.dp))
                                    Spacer(Modifier.width(4.dp))
                                    Text("复制直链")
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if (showBucketDialog) {
        var selected by remember(cfg.selectedBuckets) { mutableStateOf(cfg.selectedBuckets) }
        AlertDialog(
            onDismissRequest = { showBucketDialog = false },
            title = { Text("选择需要自动备份的本地目录") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = "全不选代表备份手机中所有相册目录（如 DCIM/Camera、Screenshots）。",
                        style = MaterialTheme.typography.bodySmall,
                    )
                    if (state.localBuckets.isEmpty()) {
                        Text(
                            text = "暂未读取到本地目录，请授予媒体读取权限后重试。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        state.localBuckets.take(10).forEach { bucket ->
                            val isChecked = selected.contains(bucket.bucketId)
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Checkbox(
                                    checked = isChecked,
                                    onCheckedChange = { chk ->
                                        selected = if (chk) selected + bucket.bucketId else selected - bucket.bucketId
                                    },
                                )
                                Text("${bucket.bucketName} (${bucket.count})", modifier = Modifier.weight(1f))
                            }
                        }
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        showBucketDialog = false
                        onUpdateConfig(cfg.copy(selectedBuckets = selected))
                    },
                ) {
                    Text("保存目录设置")
                }
            },
            dismissButton = {
                TextButton(onClick = { showBucketDialog = false }) { Text("取消") }
            },
        )
    }

    if (showTargetAlbumDialog) {
        AlertDialog(
            onDismissRequest = { showTargetAlbumDialog = false },
            title = { Text("自动备份目标相册") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    TextButton(
                        onClick = {
                            showTargetAlbumDialog = false
                            onUpdateConfig(cfg.copy(targetAlbumId = null))
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("仅存入默认家庭图库（不指定相册）")
                    }
                    state.albums.take(10).forEach { album ->
                        TextButton(
                            onClick = {
                                showTargetAlbumDialog = false
                                onUpdateConfig(cfg.copy(targetAlbumId = album.id))
                            },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(album.name)
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { showTargetAlbumDialog = false }) { Text("关闭") }
            },
        )
    }
}

@Composable
private fun BackupToggleRow(
    title: String,
    checked: Boolean,
    onChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.weight(1f),
        )
        Switch(checked = checked, onCheckedChange = onChange)
    }
}

@Composable
fun ProfileScreen(
    state: PicCoveUiState,
    onOpenTrash: () -> Unit,
    onRestoreTrash: (String) -> Unit,
    onPurgeTrash: (String) -> Unit,
    onEmptyTrash: () -> Unit,
    onOpenShares: () -> Unit,
    onRevokeShare: (ShareRecord) -> Unit,
    onOpenSessions: () -> Unit,
    onRevokeSession: (app.piccove.android.data.SessionRecord) -> Unit,
    onRevokeOthers: () -> Unit,
    onToggleBiometric: (Boolean) -> Unit,
    onThemeChange: (String) -> Unit,
    onLogout: () -> Unit,
    onCopiedMessage: (String) -> Unit,
) {
    val context = LocalContext.current
    var showTrashDialog by remember { mutableStateOf(false) }
    var showSharesDialog by remember { mutableStateOf(false) }
    var showSessionsDialog by remember { mutableStateOf(false) }
    var qrPreviewRecord by remember { mutableStateOf<ShareRecord?>(null) }

    val used = state.account?.usedBytes ?: 0L
    val quota = state.account?.user?.quotaBytes ?: 0L
    val ratio = if (quota > 0L) (used.toFloat() / quota.toFloat()).coerceIn(0f, 1f) else 0f

    LazyColumn(
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
        modifier = Modifier.fillMaxSize(),
    ) {
        // Account & Quota Card
        item {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(18.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = state.account?.user?.username ?: state.session?.username ?: "图湾用户",
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Bold,
                    )
                    Text(
                        text = state.session?.serverOrigin ?: "",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (quota > 0L) {
                        LinearProgressIndicator(
                            progress = { ratio },
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Text(
                            text = "存储空间：${formatBytes(used)} / ${formatBytes(quota)}",
                            style = MaterialTheme.typography.labelMedium,
                        )
                    } else {
                        Text(
                            text = "已用存储空间：${formatBytes(used)}",
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }

        // Management Actions Card
        item {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(8.dp)) {
                    TextButton(
                        onClick = {
                            onOpenTrash()
                            showTrashDialog = true
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Outlined.DeleteOutline, contentDescription = null)
                        Spacer(Modifier.width(10.dp))
                        Text("回收站（${state.serverSettings.trashRetentionDays} 天保留期）", modifier = Modifier.weight(1f))
                    }
                    HorizontalDivider()
                    TextButton(
                        onClick = {
                            onOpenShares()
                            showSharesDialog = true
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Outlined.Link, contentDescription = null)
                        Spacer(Modifier.width(10.dp))
                        Text("我的私密分享与二维码", modifier = Modifier.weight(1f))
                    }
                    HorizontalDivider()
                    TextButton(
                        onClick = {
                            onOpenSessions()
                            showSessionsDialog = true
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Outlined.Devices, contentDescription = null)
                        Spacer(Modifier.width(10.dp))
                        Text("在线设备与会话管理", modifier = Modifier.weight(1f))
                    }
                }
            }
        }

        // Security & Theme Card
        item {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            modifier = Modifier.weight(1f),
                        ) {
                            Icon(Icons.Outlined.Fingerprint, contentDescription = null)
                            Column {
                                Text("生物识别应用锁")
                                Text(
                                    text = "切回前台时验证指纹或面容解锁",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        Switch(
                            checked = state.biometricLockEnabled,
                            onCheckedChange = onToggleBiometric,
                        )
                    }

                    HorizontalDivider()

                    Text("外观主题", style = MaterialTheme.typography.labelLarge)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf("system" to "跟随系统", "light" to "浅色", "dark" to "深色").forEach { (mode, label) ->
                            FilterChip(
                                selected = state.themeMode == mode,
                                onClick = { onThemeChange(mode) },
                                label = { Text(label) },
                            )
                        }
                    }
                }
            }
        }

        item {
            OutlinedButton(
                onClick = onLogout,
                colors = ButtonDefaults.outlinedButtonColors(
                    contentColor = MaterialTheme.colorScheme.error,
                ),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.AutoMirrored.Outlined.Logout, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text("退出当前设备登录")
            }
        }
    }

    if (showTrashDialog) {
        AlertDialog(
            onDismissRequest = { showTrashDialog = false },
            title = { Text("回收站 (${state.trashTotal} 项 · ${formatBytes(state.trashBytes)})") },
            text = {
                if (state.trashItems.isEmpty()) {
                    Text("回收站为空。")
                } else {
                    LazyColumn(
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.height(340.dp),
                    ) {
                        items(state.trashItems, key = { it.id }) { item ->
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(46.dp)
                                        .clip(RoundedCornerShape(6.dp))
                                        .background(MaterialTheme.colorScheme.surfaceVariant),
                                ) {
                                    AsyncImage(
                                        model = item.thumbnailUrl,
                                        contentDescription = item.originalName,
                                        contentScale = ContentScale.Crop,
                                        modifier = Modifier.fillMaxSize(),
                                    )
                                }
                                Text(
                                    text = item.originalName,
                                    style = MaterialTheme.typography.bodySmall,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                IconButton(onClick = { onRestoreTrash(item.id) }) {
                                    Icon(Icons.Outlined.RestoreFromTrash, contentDescription = "恢复")
                                }
                                IconButton(onClick = { onPurgeTrash(item.id) }) {
                                    Icon(
                                        Icons.Outlined.DeleteForever,
                                        contentDescription = "彻底删除",
                                        tint = MaterialTheme.colorScheme.error,
                                    )
                                }
                            }
                        }
                    }
                }
            },
            confirmButton = {
                if (state.trashItems.isNotEmpty()) {
                    TextButton(onClick = onEmptyTrash) {
                        Text("清空回收站", color = MaterialTheme.colorScheme.error)
                    }
                }
            },
            dismissButton = {
                TextButton(onClick = { showTrashDialog = false }) { Text("关闭") }
            },
        )
    }

    if (showSharesDialog) {
        AlertDialog(
            onDismissRequest = { showSharesDialog = false },
            title = { Text("有效分享 (${state.myShares.size})") },
            text = {
                if (state.myShares.isEmpty()) {
                    Text("当前没有生效中的私密分享链接。")
                } else {
                    LazyColumn(
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.height(320.dp),
                    ) {
                        items(state.myShares, key = { it.id }) { share ->
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = share.title,
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.Medium,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    Text(
                                        text = "浏览 ${share.viewCount} 次" + if (share.hasPassword) " · 已加密" else "",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                                IconButton(onClick = { qrPreviewRecord = share }) {
                                    Icon(Icons.Outlined.QrCode2, contentDescription = "二维码")
                                }
                                IconButton(
                                    onClick = {
                                        copyToClipboard(context, "分享链接", share.url)
                                        onCopiedMessage("已复制分享链接")
                                    },
                                ) {
                                    Icon(Icons.Outlined.ContentCopy, contentDescription = "复制")
                                }
                                IconButton(onClick = { onRevokeShare(share) }) {
                                    Icon(
                                        Icons.Outlined.DeleteOutline,
                                        contentDescription = "撤销",
                                        tint = MaterialTheme.colorScheme.error,
                                    )
                                }
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { showSharesDialog = false }) { Text("关闭") }
            },
        )
    }

    if (showSessionsDialog) {
        AlertDialog(
            onDismissRequest = { showSessionsDialog = false },
            title = { Text("在线设备 (${state.sessions.size})") },
            text = {
                LazyColumn(
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.height(300.dp),
                ) {
                    items(state.sessions, key = { it.id }) { sess ->
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = sess.deviceName + if (sess.isCurrent) "（本机）" else "",
                                    fontWeight = FontWeight.Medium,
                                )
                                Text(
                                    text = "${if (sess.kind == "device") "移动端" else "网页端"} · 活跃 ${sess.lastUsedAt.take(16).replace('T', ' ')}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            if (!sess.isCurrent) {
                                TextButton(onClick = { onRevokeSession(sess) }) {
                                    Text("下线", color = MaterialTheme.colorScheme.error)
                                }
                            }
                        }
                    }
                }
            },
            confirmButton = {
                if (state.sessions.count { !it.isCurrent } > 0) {
                    TextButton(onClick = onRevokeOthers) {
                        Text("踢出其余设备", color = MaterialTheme.colorScheme.error)
                    }
                }
            },
            dismissButton = {
                TextButton(onClick = { showSessionsDialog = false }) { Text("关闭") }
            },
        )
    }

    qrPreviewRecord?.let { rec ->
        ShareResultQrDialog(
            record = rec,
            onDismiss = { qrPreviewRecord = null },
        )
    }
}
