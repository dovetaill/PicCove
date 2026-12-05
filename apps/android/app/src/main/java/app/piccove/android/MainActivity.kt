package app.piccove.android

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Backup
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.PersonOutline
import androidx.compose.material.icons.outlined.PhotoAlbum
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import app.piccove.android.ui.AlbumsScreen
import app.piccove.android.ui.BackupScreen
import app.piccove.android.ui.ConnectScreen
import app.piccove.android.ui.LightboxViewer
import app.piccove.android.ui.PhotosScreen
import app.piccove.android.ui.PicCoveViewModel
import app.piccove.android.ui.ProfileScreen
import app.piccove.android.ui.theme.PicCoveTheme

class MainActivity : FragmentActivity() {
    private val viewModel: PicCoveViewModel by viewModels()
    private var appUnlocked by mutableStateOf(false)
    private val pendingSharedUris = mutableStateOf<List<Uri>>(emptyList())

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (savedInstanceState == null) {
            dispatchIncomingIntent(intent)
        }

        setContent {
            val state by viewModel.state.collectAsState()
            var selectedTab by rememberSaveable { mutableIntStateOf(0) }
            val snackbarHostState = remember { SnackbarHostState() }

            LaunchedEffect(state.snackbarMessage) {
                val msg = state.snackbarMessage
                if (!msg.isNullOrBlank()) {
                    snackbarHostState.showSnackbar(msg)
                    viewModel.consumeSnackbar()
                }
            }

            LaunchedEffect(state.session, state.biometricLockEnabled, appUnlocked, pendingSharedUris.value) {
                val unlocked = !state.biometricLockEnabled || appUnlocked
                if (state.session != null && unlocked && pendingSharedUris.value.isNotEmpty()) {
                    val uris = pendingSharedUris.value
                    pendingSharedUris.value = emptyList()
                    selectedTab = 2
                    viewModel.enqueueUploads(uris)
                }
            }

            LaunchedEffect(state.session, state.biometricLockEnabled) {
                if (state.session != null && state.biometricLockEnabled && !appUnlocked) {
                    promptBiometricUnlock()
                }
            }

            PicCoveTheme(themeMode = state.themeMode) {
                when {
                    state.bootstrapping -> {
                        Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator()
                        }
                    }

                    state.session == null -> {
                        ConnectScreen(
                            initialServer = state.lastServerOrigin,
                            initialUsername = state.lastUsername,
                            busy = state.authBusy,
                            errorText = state.authError,
                            onScanPairUri = viewModel::handleQrOrPairUri,
                            onPasswordLogin = viewModel::loginWithPassword,
                        )
                    }

                    state.biometricLockEnabled && !appUnlocked -> {
                        Scaffold { padding ->
                            Column(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .padding(padding),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.Center,
                            ) {
                                Icon(
                                    Icons.Outlined.Lock,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(48.dp),
                                )
                                Spacer(Modifier.height(14.dp))
                                Text("图湾应用锁已开启", style = MaterialTheme.typography.titleMedium)
                                Spacer(Modifier.height(16.dp))
                                Button(onClick = { promptBiometricUnlock() }) {
                                    Text("验证指纹 / 面容解锁")
                                }
                                Spacer(Modifier.height(8.dp))
                                TextButton(onClick = viewModel::logout) {
                                    Text("退出当前账号")
                                }
                            }
                        }
                    }

                    else -> {
                        Scaffold(
                            snackbarHost = { SnackbarHost(snackbarHostState) },
                            bottomBar = {
                                NavigationBar {
                                    NavigationBarItem(
                                        selected = selectedTab == 0,
                                        onClick = { selectedTab = 0 },
                                        icon = { Icon(Icons.Outlined.PhotoLibrary, contentDescription = null) },
                                        label = { Text("照片") },
                                    )
                                    NavigationBarItem(
                                        selected = selectedTab == 1,
                                        onClick = { selectedTab = 1 },
                                        icon = { Icon(Icons.Outlined.PhotoAlbum, contentDescription = null) },
                                        label = { Text("相册") },
                                    )
                                    NavigationBarItem(
                                        selected = selectedTab == 2,
                                        onClick = { selectedTab = 2 },
                                        icon = { Icon(Icons.Outlined.Backup, contentDescription = null) },
                                        label = { Text("备份") },
                                    )
                                    NavigationBarItem(
                                        selected = selectedTab == 3,
                                        onClick = { selectedTab = 3 },
                                        icon = { Icon(Icons.Outlined.PersonOutline, contentDescription = null) },
                                        label = { Text("我的") },
                                    )
                                }
                            },
                        ) { innerPadding ->
                            Box(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .padding(innerPadding),
                            ) {
                                when (selectedTab) {
                                    0 -> PhotosScreen(
                                        state = state,
                                        onRefresh = { viewModel.refreshPhotos(reset = true) },
                                        onLoadMore = { viewModel.refreshPhotos(reset = false) },
                                        onSceneChange = viewModel::setSceneFilter,
                                        onMediaChange = viewModel::setMediaFilter,
                                        onToggleFavoriteOnly = viewModel::toggleFavoriteFilter,
                                        onSearchQueryChange = viewModel::setSearchQuery,
                                        onSearchSubmit = viewModel::submitSearch,
                                        onClearCollectionFilter = viewModel::clearCollectionFilter,
                                        onPhotoClick = { idx -> viewModel.openLightbox(idx) },
                                        onToggleSelect = viewModel::toggleSelect,
                                        onClearSelection = viewModel::clearSelection,
                                        onUploadPicked = { uris -> viewModel.enqueueUploads(uris) },
                                        onBatchFavorite = { fav ->
                                            viewModel.runBatchAction(action = "favorite", isFavorite = fav)
                                        },
                                        onBatchVisibility = { pub ->
                                            viewModel.runBatchAction(action = "visibility", isPublic = pub)
                                        },
                                        onBatchAddAlbum = { albumId ->
                                            viewModel.runBatchAction(action = "add_album", albumId = albumId)
                                        },
                                        onBatchTrash = {
                                            viewModel.runBatchAction(action = "trash")
                                        },
                                        onBatchShiftTime = { mins, clear ->
                                            viewModel.runBatchAction(
                                                action = "taken_at",
                                                shiftMinutes = if (clear) null else mins,
                                                clearTakenAt = clear,
                                            )
                                        },
                                        onBatchRename = { prefix ->
                                            viewModel.runBatchAction(action = "rename", prefix = prefix)
                                        },
                                    )

                                    1 -> AlbumsScreen(
                                        state = state,
                                        imageThumbUrl = viewModel::imageThumbUrl,
                                        faceThumbUrl = viewModel::faceThumbUrl,
                                        onOpenAlbum = { album ->
                                            viewModel.openCollectionFilter(album = album)
                                            selectedTab = 0
                                        },
                                        onOpenPerson = { person ->
                                            viewModel.openCollectionFilter(person = person)
                                            selectedTab = 0
                                        },
                                        onOpenPlace = { place ->
                                            viewModel.openCollectionFilter(place = place)
                                            selectedTab = 0
                                        },
                                        onOpenAiCategory = { cat ->
                                            viewModel.openCollectionFilter(aiCategory = cat)
                                            selectedTab = 0
                                        },
                                        onCreateAlbum = viewModel::createAlbum,
                                        onDeleteAlbum = viewModel::deleteAlbum,
                                        onRenameOrHidePerson = viewModel::updatePersonCluster,
                                        onLoadHiddenPeople = viewModel::loadHiddenPeople,
                                        onCreateAlbumShare = { albumId, ttlHours, password, allowDownload ->
                                            viewModel.createShareLink(
                                                targetId = albumId,
                                                isAlbum = true,
                                                ttlHours = ttlHours,
                                                maxViews = null,
                                                password = password,
                                                allowDownload = allowDownload,
                                            )
                                        },
                                    )

                                    2 -> BackupScreen(
                                        state = state,
                                        onUpdateConfig = viewModel::updateAutoBackup,
                                        onTriggerBackupNow = viewModel::triggerAutoBackupNow,
                                        onRefreshLocalFolders = viewModel::refreshLocalBackupStats,
                                        onClearFinishedQueue = viewModel::clearFinishedUploads,
                                        onCopiedMessage = viewModel::showMessage,
                                    )

                                    3 -> ProfileScreen(
                                        state = state,
                                        onOpenTrash = viewModel::refreshTrash,
                                        onRestoreTrash = viewModel::restoreTrashItem,
                                        onPurgeTrash = viewModel::purgeTrashItem,
                                        onEmptyTrash = viewModel::emptyTrashAll,
                                        onOpenShares = viewModel::refreshMyShares,
                                        onRevokeShare = viewModel::revokeShare,
                                        onOpenSessions = viewModel::refreshSessions,
                                        onRevokeSession = viewModel::revokeDeviceSession,
                                        onRevokeOthers = viewModel::revokeOtherSessions,
                                        onToggleBiometric = { enabled ->
                                            if (enabled) {
                                                if (canUseBiometricOrDeviceCredential()) {
                                                    appUnlocked = true
                                                    viewModel.setBiometricLock(true)
                                                } else {
                                                    viewModel.showMessage("请先在手机系统设置中开启锁屏密码或生物特征")
                                                }
                                            } else {
                                                viewModel.setBiometricLock(false)
                                            }
                                        },
                                        onThemeChange = viewModel::setThemeMode,
                                        onLogout = viewModel::logout,
                                        onCopiedMessage = viewModel::showMessage,
                                    )
                                }
                            }
                        }

                        state.lightboxIndex?.let { index ->
                            LightboxViewer(
                                photos = state.photos,
                                initialIndex = index,
                                albums = state.albums,
                                activeAlbum = state.activeAlbum,
                                onClose = { viewModel.openLightbox(null) },
                                onToggleFavorite = viewModel::toggleFavoriteSingle,
                                onToggleVisibility = viewModel::toggleVisibilitySingle,
                                onRotate = { item -> viewModel.rotateSingle(item, clockwise = true) },
                                onTrash = viewModel::trashSingle,
                                onUpdateAlbums = viewModel::updateSingleAlbums,
                                onSetAlbumCover = viewModel::setAsAlbumCover,
                                onCreateShare = { imageId, ttlHours, password, allowDownload ->
                                    viewModel.createShareLink(
                                        targetId = imageId,
                                        isAlbum = false,
                                        ttlHours = ttlHours,
                                        maxViews = null,
                                        password = password,
                                        allowDownload = allowDownload,
                                    )
                                },
                                onCopiedMessage = viewModel::showMessage,
                            )
                        }

                        if (state.pendingSwitchPairUri != null) {
                            AlertDialog(
                                onDismissRequest = viewModel::dismissAccountSwitch,
                                title = { Text("切换图湾连接账号？") },
                                text = {
                                    Text("当前已登录「${state.session?.username}」，确认使用新的扫码配对信息替换当前设备连接吗？")
                                },
                                confirmButton = {
                                    Button(onClick = viewModel::confirmAccountSwitch) {
                                        Text("确认切换")
                                    }
                                },
                                dismissButton = {
                                    TextButton(onClick = viewModel::dismissAccountSwitch) {
                                        Text("取消")
                                    }
                                },
                            )
                        }
                    }
                }
            }
        }
    }

    override fun onStop() {
        super.onStop()
        if (!isChangingConfigurations) {
            appUnlocked = false
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        dispatchIncomingIntent(intent)
    }

    private fun dispatchIncomingIntent(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_VIEW -> {
                val data = intent.dataString
                if (!data.isNullOrBlank() && data.startsWith("piccove://")) {
                    viewModel.handleQrOrPairUri(data)
                }
            }

            Intent.ACTION_SEND -> {
                extractSingleUri(intent)?.let { uri ->
                    pendingSharedUris.value = listOf(uri)
                }
            }

            Intent.ACTION_SEND_MULTIPLE -> {
                val uris = extractMultipleUris(intent)
                if (uris.isNotEmpty()) {
                    pendingSharedUris.value = uris
                }
            }
        }
    }

    private fun extractSingleUri(intent: Intent): Uri? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(Intent.EXTRA_STREAM)
        }
    }

    private fun extractMultipleUris(intent: Intent): List<Uri> {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java) ?: emptyList()
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM) ?: emptyList()
        }
    }

    private fun canUseBiometricOrDeviceCredential(): Boolean {
        val manager = BiometricManager.from(this)
        val authenticators = BiometricManager.Authenticators.BIOMETRIC_STRONG or
            BiometricManager.Authenticators.BIOMETRIC_WEAK or
            BiometricManager.Authenticators.DEVICE_CREDENTIAL
        return manager.canAuthenticate(authenticators) == BiometricManager.BIOMETRIC_SUCCESS
    }

    private fun promptBiometricUnlock() {
        val authenticators = BiometricManager.Authenticators.BIOMETRIC_STRONG or
            BiometricManager.Authenticators.BIOMETRIC_WEAK or
            BiometricManager.Authenticators.DEVICE_CREDENTIAL
        if (!canUseBiometricOrDeviceCredential()) {
            viewModel.showMessage("系统未开启锁屏或生物识别，请先恢复系统锁屏或退出重登")
            return
        }
        val executor = ContextCompat.getMainExecutor(this)
        val prompt = BiometricPrompt(
            this,
            executor,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    appUnlocked = true
                }
            },
        )
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle("解锁 PicCove 图湾")
            .setSubtitle("验证身份以查看私密照片与相册")
            .setAllowedAuthenticators(authenticators)
            .build()
        prompt.authenticate(info)
    }
}
