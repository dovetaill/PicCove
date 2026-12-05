package app.piccove.android.ui

import android.app.Application
import android.net.Uri
import android.os.Build
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import app.piccove.android.BuildConfig
import app.piccove.android.ServerAddress
import app.piccove.android.data.AccountInfo
import app.piccove.android.data.AlbumItem
import app.piccove.android.data.ApiException
import app.piccove.android.data.AutoBackupConfig
import app.piccove.android.data.AutoBackupWorker
import app.piccove.android.data.BackupDatabase
import app.piccove.android.data.KeystoreSessionStore
import app.piccove.android.data.MediaBucket
import app.piccove.android.data.PersonClusterItem
import app.piccove.android.data.PicCoveApi
import app.piccove.android.data.PicCoveHttp
import app.piccove.android.data.PictureItem
import app.piccove.android.data.PlaceBucketItem
import app.piccove.android.data.SavedSession
import app.piccove.android.data.ServerSettings
import app.piccove.android.data.SessionRecord
import app.piccove.android.data.ShareRecord
import app.piccove.android.data.SmartSummaryData
import app.piccove.android.data.UploadQueueEntry
import app.piccove.android.data.scanLocalMediaBuckets
import coil3.SingletonImageLoader
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger

data class PicCoveUiState(
    val bootstrapping: Boolean = true,
    val session: SavedSession? = null,
    val lastServerOrigin: String = "",
    val lastUsername: String = "",
    val account: AccountInfo? = null,
    val serverSettings: ServerSettings = ServerSettings(),
    val authBusy: Boolean = false,
    val authError: String? = null,

    val photos: List<PictureItem> = emptyList(),
    val photosLoading: Boolean = false,
    val photosHasMore: Boolean = false,
    val photosTotal: Int = 0,
    val photosPage: Int = 1,
    val sceneFilter: String? = null,
    val mediaFilter: String? = null,
    val favoriteOnly: Boolean = false,
    val searchQuery: String = "",
    val activeAlbum: AlbumItem? = null,
    val activePerson: PersonClusterItem? = null,
    val activePlace: PlaceBucketItem? = null,
    val activeAiCategory: String? = null,
    val selectedIds: Set<String> = emptySet(),
    val lightboxIndex: Int? = null,

    val albums: List<AlbumItem> = emptyList(),
    val people: List<PersonClusterItem> = emptyList(),
    val hiddenPeople: List<PersonClusterItem> = emptyList(),
    val smartSummary: SmartSummaryData = SmartSummaryData(emptyList(), emptyList()),
    val albumsLoading: Boolean = false,

    val uploadQueue: List<UploadQueueEntry> = emptyList(),
    val autoBackup: AutoBackupConfig = AutoBackupConfig(),
    val localBuckets: List<MediaBucket> = emptyList(),
    val backedUpCount: Int = 0,

    val trashItems: List<PictureItem> = emptyList(),
    val trashTotal: Int = 0,
    val trashBytes: Long = 0L,
    val trashRetentionDays: Int = 30,
    val myShares: List<ShareRecord> = emptyList(),
    val sessions: List<SessionRecord> = emptyList(),

    val biometricLockEnabled: Boolean = false,
    val themeMode: String = "system",
    val pendingSwitchPairUri: String? = null,
    val snackbarMessage: String? = null,
)

class PicCoveViewModel(application: Application) : AndroidViewModel(application) {
    private val store = KeystoreSessionStore(application)
    private val backupDb = BackupDatabase(application)
    private val sessionGen = AtomicInteger(0)

    private val _state = MutableStateFlow(
        PicCoveUiState(
            lastServerOrigin = store.lastServerOrigin(),
            lastUsername = store.lastUsername(),
            autoBackup = store.loadAutoBackupConfig(),
            biometricLockEnabled = store.biometricLockEnabled,
            themeMode = store.themeMode,
        ),
    )
    val state: StateFlow<PicCoveUiState> = _state.asStateFlow()

    init {
        PicCoveHttp.onUnauthorized = {
            sessionGen.incrementAndGet()
            store.clearSession()
            PicCoveHttp.clearCredentials()
            clearImageCaches()
            _state.update {
                resetScopedState(it).copy(
                    snackbarMessage = "登录会话已过期，请重新连接",
                )
            }
        }
        bootstrap()
    }

    private fun clearImageCaches() {
        val loader = SingletonImageLoader.get(getApplication())
        loader.memoryCache?.clear()
        viewModelScope.launch(Dispatchers.IO) {
            try {
                loader.diskCache?.clear()
            } catch (_: Exception) {
            }
        }
    }

    private fun resetScopedState(base: PicCoveUiState): PicCoveUiState = base.copy(
        session = null,
        account = null,
        photos = emptyList(),
        photosTotal = 0,
        photosHasMore = false,
        photosPage = 1,
        selectedIds = emptySet(),
        lightboxIndex = null,
        activeAlbum = null,
        activePerson = null,
        activePlace = null,
        activeAiCategory = null,
        albums = emptyList(),
        people = emptyList(),
        hiddenPeople = emptyList(),
        smartSummary = SmartSummaryData(emptyList(), emptyList()),
        uploadQueue = emptyList(),
        autoBackup = AutoBackupConfig(),
        trashItems = emptyList(),
        trashTotal = 0,
        trashBytes = 0L,
        myShares = emptyList(),
        sessions = emptyList(),
        pendingSwitchPairUri = null,
    )

    private fun currentApi(): PicCoveApi? {
        val s = _state.value.session ?: return null
        return PicCoveApi(s.serverOrigin, s.sessionToken)
    }

    fun consumeSnackbar() {
        _state.update { it.copy(snackbarMessage = null) }
    }

    fun showMessage(msg: String) {
        _state.update { it.copy(snackbarMessage = msg) }
    }

    private fun bootstrap() {
        viewModelScope.launch {
            val saved = store.loadSession()
            if (saved == null) {
                _state.update { it.copy(bootstrapping = false) }
                return@launch
            }
            PicCoveHttp.updateCredentials(saved.serverOrigin, saved.sessionToken)
            _state.update { it.copy(session = saved, bootstrapping = false) }
            refreshAllData()
        }
    }

    fun refreshAllData() {
        refreshAccountAndSettings()
        refreshPhotos(reset = true)
        refreshAlbumsAndSmart()
        refreshLocalBackupStats()
    }

    fun refreshAccountAndSettings() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                val me = api.fetchMe()
                val settings = api.fetchSettings()
                _state.update { it.copy(account = me, serverSettings = settings) }
            } catch (e: Exception) {
                if (e is ApiException && e.statusCode == 401) return@launch
            }
        }
    }

    fun loginWithPassword(
        rawServer: String,
        username: String,
        password: String,
        totpOrRecoveryCode: String,
    ) {
        viewModelScope.launch {
            _state.update { it.copy(authBusy = true, authError = null) }
            try {
                val origin = ServerAddress.parse(rawServer, BuildConfig.DEBUG)
                val api = PicCoveApi(origin)
                val deviceName = defaultDeviceName()
                val auth = api.deviceLogin(
                    username = username,
                    password = password,
                    code = totpOrRecoveryCode,
                    deviceName = deviceName,
                )
                completeLogin(origin, auth.sessionToken, auth.user.id, auth.user.username)
            } catch (e: Exception) {
                _state.update {
                    it.copy(authBusy = false, authError = e.message ?: "连接失败")
                }
            }
        }
    }

    fun handleQrOrPairUri(rawUri: String, confirmedSwitch: Boolean = false) {
        if (_state.value.session != null && !confirmedSwitch) {
            _state.update { it.copy(pendingSwitchPairUri = rawUri) }
            return
        }
        viewModelScope.launch {
            _state.update { it.copy(authBusy = true, authError = null, pendingSwitchPairUri = null) }
            try {
                val parsed = ServerAddress.parsePairUri(rawUri, BuildConfig.DEBUG)
                if (parsed.pairCode == null) {
                    if (_state.value.session != null) {
                        logout()
                    }
                    _state.update {
                        it.copy(
                            authBusy = false,
                            lastServerOrigin = parsed.serverOrigin,
                            snackbarMessage = "已填入服务器地址，请输入账号密码登录",
                        )
                    }
                    return@launch
                }
                val api = PicCoveApi(parsed.serverOrigin)
                val auth = api.consumeDevicePair(parsed.pairCode, defaultDeviceName())
                completeLogin(
                    origin = parsed.serverOrigin,
                    token = auth.sessionToken,
                    userId = auth.user.id,
                    username = auth.user.username,
                )
            } catch (e: Exception) {
                _state.update {
                    it.copy(authBusy = false, authError = e.message ?: "扫码配对失败")
                }
            }
        }
    }

    fun confirmAccountSwitch() {
        val pending = _state.value.pendingSwitchPairUri ?: return
        handleQrOrPairUri(pending, confirmedSwitch = true)
    }

    fun dismissAccountSwitch() {
        _state.update { it.copy(pendingSwitchPairUri = null) }
    }

    private fun completeLogin(origin: String, token: String, userId: String, username: String) {
        sessionGen.incrementAndGet()
        clearImageCaches()
        store.saveSession(origin, token, userId, username)
        PicCoveHttp.updateCredentials(origin, token)
        val saved = SavedSession(origin, token, userId, username)
        val scopedBackup = store.loadAutoBackupConfig(saved)
        _state.update {
            resetScopedState(it).copy(
                authBusy = false,
                authError = null,
                session = saved,
                autoBackup = scopedBackup,
                lastServerOrigin = origin,
                lastUsername = username,
                snackbarMessage = "已连接至 $username",
            )
        }
        AutoBackupWorker.schedule(getApplication(), scopedBackup)
        refreshAllData()
    }

    fun logout() {
        val api = currentApi()
        sessionGen.incrementAndGet()
        store.clearSession()
        PicCoveHttp.clearCredentials()
        clearImageCaches()
        AutoBackupWorker.schedule(getApplication(), AutoBackupConfig(enabled = false))
        _state.update {
            resetScopedState(it).copy(
                snackbarMessage = "已退出当前设备会话",
            )
        }
        if (api != null) {
            viewModelScope.launch {
                try {
                    api.logout()
                } catch (_: Exception) {
                }
            }
        }
    }

    fun setSceneFilter(scene: String?) {
        _state.update { it.copy(sceneFilter = scene, selectedIds = emptySet()) }
        refreshPhotos(reset = true)
    }

    fun setMediaFilter(mediaKind: String?) {
        _state.update { it.copy(mediaFilter = mediaKind, selectedIds = emptySet()) }
        refreshPhotos(reset = true)
    }

    fun toggleFavoriteFilter() {
        _state.update { it.copy(favoriteOnly = !it.favoriteOnly, selectedIds = emptySet()) }
        refreshPhotos(reset = true)
    }

    fun setSearchQuery(q: String) {
        _state.update { it.copy(searchQuery = q) }
    }

    fun submitSearch() {
        refreshPhotos(reset = true)
    }

    fun openCollectionFilter(
        album: AlbumItem? = null,
        person: PersonClusterItem? = null,
        place: PlaceBucketItem? = null,
        aiCategory: String? = null,
    ) {
        _state.update {
            it.copy(
                activeAlbum = album,
                activePerson = person,
                activePlace = place,
                activeAiCategory = aiCategory,
                selectedIds = emptySet(),
            )
        }
        refreshPhotos(reset = true)
    }

    fun clearCollectionFilter() {
        openCollectionFilter()
    }

    fun refreshPhotos(reset: Boolean = true) {
        val api = currentApi() ?: return
        val gen = sessionGen.get()
        val snap = _state.value
        if (snap.photosLoading && !reset) return
        val nextPage = if (reset) 1 else snap.photosPage + 1

        viewModelScope.launch {
            _state.update { it.copy(photosLoading = true) }
            try {
                val res = api.listImages(
                    page = nextPage,
                    scene = snap.sceneFilter,
                    mediaKind = snap.mediaFilter,
                    favorite = if (snap.favoriteOnly) true else null,
                    albumId = snap.activeAlbum?.id,
                    personId = snap.activePerson?.id,
                    placePath = snap.activePlace?.placePath,
                    aiCategory = snap.activeAiCategory,
                    query = snap.searchQuery,
                )
                if (sessionGen.get() != gen) return@launch
                _state.update { cur ->
                    val merged = if (reset) res.items else (cur.photos + res.items).distinctBy { it.id }
                    cur.copy(
                        photos = merged,
                        photosLoading = false,
                        photosHasMore = res.hasMore,
                        photosTotal = res.total,
                        photosPage = nextPage,
                    )
                }
            } catch (e: Exception) {
                if (sessionGen.get() != gen) return@launch
                _state.update {
                    it.copy(photosLoading = false, snackbarMessage = e.message ?: "加载照片失败")
                }
            }
        }
    }

    fun toggleSelect(id: String) {
        _state.update { cur ->
            val next = cur.selectedIds.toMutableSet()
            if (!next.add(id)) next.remove(id)
            cur.copy(selectedIds = next)
        }
    }

    fun clearSelection() {
        _state.update { it.copy(selectedIds = emptySet()) }
    }

    fun openLightbox(index: Int?) {
        _state.update { it.copy(lightboxIndex = index) }
    }

    fun enqueueUploads(
        uris: List<Uri>,
        isPrivate: Boolean = true,
        stripMetadata: Boolean = false,
        scene: String = "album",
        albumId: String? = _state.value.activeAlbum?.id,
    ) {
        val api = currentApi() ?: run {
            showMessage("请先连接图湾服务器后再上传")
            return
        }
        val gen = sessionGen.get()
        if (uris.isEmpty()) return

        val entries = uris.map { uri ->
            val localId = UUID.randomUUID().toString()
            uri to UploadQueueEntry(
                localId = localId,
                name = uri.lastPathSegment ?: "媒体文件",
                progress = 0,
                status = "等待上传",
            )
        }
        _state.update { it.copy(uploadQueue = entries.map { e -> e.second } + it.uploadQueue) }

        viewModelScope.launch {
            var successCount = 0
            for ((uri, entry) in entries) {
                if (sessionGen.get() != gen) return@launch
                updateQueueItem(entry.localId) { it.copy(status = "上传中", progress = 1) }
                try {
                    val item = api.uploadMedia(
                        context = getApplication(),
                        uri = uri,
                        isPrivate = isPrivate,
                        stripMetadata = stripMetadata,
                        scene = scene,
                        albumId = albumId,
                        onProgress = { pct ->
                            if (sessionGen.get() == gen) {
                                updateQueueItem(entry.localId) { q -> q.copy(progress = pct) }
                            }
                        },
                    )
                    if (sessionGen.get() != gen) return@launch
                    successCount++
                    updateQueueItem(entry.localId) {
                        it.copy(
                            name = item.originalName,
                            progress = 100,
                            status = if (item.duplicate) "秒传去重" else "已完成",
                            result = item,
                        )
                    }
                } catch (e: Exception) {
                    if (sessionGen.get() != gen) return@launch
                    updateQueueItem(entry.localId) {
                        it.copy(status = "失败", error = e.message ?: "上传失败")
                    }
                }
            }
            if (successCount > 0 && sessionGen.get() == gen) {
                showMessage("已完成 $successCount 个文件私有上传")
                refreshPhotos(reset = true)
                refreshAccountAndSettings()
                refreshAlbumsAndSmart()
            }
        }
    }

    private fun updateQueueItem(localId: String, transform: (UploadQueueEntry) -> UploadQueueEntry) {
        _state.update { cur ->
            cur.copy(
                uploadQueue = cur.uploadQueue.map { if (it.localId == localId) transform(it) else it },
            )
        }
    }

    fun clearFinishedUploads() {
        _state.update { cur ->
            cur.copy(uploadQueue = cur.uploadQueue.filter { it.status == "上传中" || it.status == "等待上传" })
        }
    }

    fun toggleFavoriteSingle(item: PictureItem) {
        val api = currentApi() ?: return
        val nextFav = !item.isFavorite
        viewModelScope.launch {
            try {
                api.updateImage(id = item.id, isFavorite = nextFav)
                replacePhotoInState(item.copy(isFavorite = nextFav))
            } catch (e: Exception) {
                showMessage(e.message ?: "操作失败")
            }
        }
    }

    fun toggleVisibilitySingle(item: PictureItem) {
        val api = currentApi() ?: return
        val nextPublic = !item.isPublic
        viewModelScope.launch {
            try {
                api.updateVisibility(id = item.id, isPublic = nextPublic)
                replacePhotoInState(item.copy(isPublic = nextPublic))
                showMessage(if (nextPublic) "已设为公开外链" else "已设为私有保护")
            } catch (e: Exception) {
                showMessage(e.message ?: "修改权限失败")
            }
        }
    }

    fun updateSingleAlbums(item: PictureItem, albumIds: List<String>) {
        val api = currentApi() ?: return
        val distinctIds = albumIds.distinct()
        viewModelScope.launch {
            try {
                api.updateImage(id = item.id, albumIds = distinctIds)
                replacePhotoInState(
                    item.copy(
                        albumIds = distinctIds,
                        albumId = distinctIds.firstOrNull(),
                    ),
                )
                refreshAlbumsAndSmart()
                showMessage("已更新所属相册")
            } catch (e: Exception) {
                showMessage(e.message ?: "更新相册失败")
            }
        }
    }

    fun rotateSingle(item: PictureItem, clockwise: Boolean = true) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                val updated = api.rotateImage(item.id, clockwise)
                replacePhotoInState(updated)
                showMessage("已无损旋转并同步人脸坐标")
            } catch (e: Exception) {
                showMessage(e.message ?: "旋转失败")
            }
        }
    }

    fun setAsAlbumCover(album: AlbumItem, imageId: String) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.updateAlbum(
                    id = album.id,
                    name = album.name,
                    description = album.description ?: "",
                    coverImageId = imageId,
                    updateCover = true,
                )
                refreshAlbumsAndSmart()
                showMessage("已设为「${album.name}」封面")
            } catch (e: Exception) {
                showMessage(e.message ?: "设置封面失败")
            }
        }
    }

    fun trashSingle(item: PictureItem) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.trashSingle(item.id)
                _state.update { cur ->
                    val remaining = cur.photos.filterNot { it.id == item.id }
                    val nextIdx = cur.lightboxIndex?.let { idx ->
                        if (remaining.isEmpty()) null else idx.coerceAtMost(remaining.lastIndex)
                    }
                    cur.copy(
                        photos = remaining,
                        photosTotal = (cur.photosTotal - 1).coerceAtLeast(0),
                        lightboxIndex = nextIdx,
                        snackbarMessage = "已移入回收站",
                    )
                }
                refreshAccountAndSettings()
            } catch (e: Exception) {
                showMessage(e.message ?: "移入回收站失败")
            }
        }
    }

    fun runBatchAction(
        action: String,
        albumId: String? = null,
        isFavorite: Boolean? = null,
        isPublic: Boolean? = null,
        shiftMinutes: Int? = null,
        clearTakenAt: Boolean = false,
        prefix: String? = null,
    ) {
        val api = currentApi() ?: return
        val ids = _state.value.selectedIds.toList()
        if (ids.isEmpty()) return

        viewModelScope.launch {
            try {
                var count = 0
                for (chunk in ids.chunked(48)) {
                    count += api.batchImages(
                        ids = chunk,
                        action = action,
                        albumId = albumId,
                        isFavorite = isFavorite,
                        isPublic = isPublic,
                        shiftMinutes = shiftMinutes,
                        clearTakenAt = clearTakenAt,
                        prefix = prefix,
                    )
                }
                _state.update { it.copy(selectedIds = emptySet()) }
                showMessage("已批量处理 $count 项")
                refreshPhotos(reset = true)
                refreshAlbumsAndSmart()
                refreshAccountAndSettings()
            } catch (e: Exception) {
                showMessage(e.message ?: "批量操作失败")
            }
        }
    }

    private fun replacePhotoInState(updated: PictureItem) {
        _state.update { cur ->
            cur.copy(photos = cur.photos.map { if (it.id == updated.id) updated else it })
        }
    }

    fun refreshAlbumsAndSmart() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            _state.update { it.copy(albumsLoading = true) }
            try {
                val albums = api.listAlbums()
                val people = try {
                    api.listPeople(includeSingletons = false, includeHidden = false)
                } catch (_: Exception) {
                    emptyList()
                }
                val smart = try {
                    api.fetchSmartSummary()
                } catch (_: Exception) {
                    SmartSummaryData(emptyList(), emptyList())
                }
                _state.update {
                    it.copy(
                        albums = albums,
                        people = people,
                        smartSummary = smart,
                        albumsLoading = false,
                    )
                }
            } catch (e: Exception) {
                _state.update { it.copy(albumsLoading = false) }
            }
        }
    }

    fun loadHiddenPeople() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                val all = api.listPeople(includeSingletons = true, includeHidden = true)
                _state.update { it.copy(hiddenPeople = all.filter { p -> p.hidden }) }
            } catch (e: Exception) {
                showMessage(e.message ?: "读取已隐藏人物失败")
            }
        }
    }

    fun updatePersonCluster(personId: String, newName: String? = null, includeName: Boolean = false, hidden: Boolean? = null) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.updatePerson(personId, name = newName, includeName = includeName, hidden = hidden)
                refreshAlbumsAndSmart()
                if (hidden != null) loadHiddenPeople()
                showMessage("人物信息已更新")
            } catch (e: Exception) {
                showMessage(e.message ?: "更新人物失败")
            }
        }
    }

    fun createAlbum(name: String, description: String, parentId: String?) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.createAlbum(name, description, parentId)
                refreshAlbumsAndSmart()
                showMessage("相册已创建")
            } catch (e: Exception) {
                showMessage(e.message ?: "创建相册失败")
            }
        }
    }

    fun deleteAlbum(album: AlbumItem) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.deleteAlbum(album.id)
                if (_state.value.activeAlbum?.id == album.id) {
                    _state.update { it.copy(activeAlbum = null) }
                    refreshPhotos(reset = true)
                }
                refreshAlbumsAndSmart()
                showMessage("已删除相册「${album.name}」")
            } catch (e: Exception) {
                showMessage(e.message ?: "删除相册失败")
            }
        }
    }

    suspend fun createShareLink(
        targetId: String,
        isAlbum: Boolean,
        ttlHours: Int?,
        maxViews: Int?,
        password: String?,
        allowDownload: Boolean,
    ): ShareRecord? {
        val api = currentApi() ?: return null
        return try {
            val created = api.createShare(targetId, isAlbum, ttlHours, maxViews, password, allowDownload)
            refreshMyShares()
            created
        } catch (e: Exception) {
            showMessage(e.message ?: "创建分享失败")
            null
        }
    }

    fun refreshTrash() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                val res = api.listTrash(page = 1)
                _state.update {
                    it.copy(
                        trashItems = res.items,
                        trashTotal = res.total,
                        trashBytes = res.trashBytes,
                        trashRetentionDays = res.retentionDays,
                    )
                }
            } catch (e: Exception) {
                showMessage(e.message ?: "加载回收站失败")
            }
        }
    }

    fun restoreTrashItem(id: String) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.restoreTrash(listOf(id))
                refreshTrash()
                refreshPhotos(reset = true)
                showMessage("已恢复至图库")
            } catch (e: Exception) {
                showMessage(e.message ?: "恢复失败")
            }
        }
    }

    fun purgeTrashItem(id: String) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.purgeTrash(listOf(id))
                refreshTrash()
                refreshAccountAndSettings()
                showMessage("已彻底删除")
            } catch (e: Exception) {
                showMessage(e.message ?: "彻底删除失败")
            }
        }
    }

    fun emptyTrashAll() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.emptyTrash()
                refreshTrash()
                refreshAccountAndSettings()
                showMessage("回收站已清空")
            } catch (e: Exception) {
                showMessage(e.message ?: "清空回收站失败")
            }
        }
    }

    fun refreshMyShares() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                val list = api.listMyShares()
                _state.update { it.copy(myShares = list) }
            } catch (e: Exception) {
                showMessage(e.message ?: "获取分享列表失败")
            }
        }
    }

    fun revokeShare(record: ShareRecord) {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.revokeShare(record)
                refreshMyShares()
                showMessage("分享链接已撤销")
            } catch (e: Exception) {
                showMessage(e.message ?: "撤销分享失败")
            }
        }
    }

    fun refreshSessions() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                val list = api.listSessions()
                _state.update { it.copy(sessions = list) }
            } catch (e: Exception) {
                showMessage(e.message ?: "获取在线设备失败")
            }
        }
    }

    fun revokeDeviceSession(session: SessionRecord) {
        if (session.isCurrent) {
            logout()
            return
        }
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                api.revokeSession(session.id)
                refreshSessions()
                showMessage("已下线设备「${session.deviceName}」")
            } catch (e: Exception) {
                showMessage(e.message ?: "移除设备失败")
            }
        }
    }

    fun revokeOtherSessions() {
        val api = currentApi() ?: return
        viewModelScope.launch {
            try {
                val count = api.revokeOtherSessions()
                refreshSessions()
                showMessage("已踢出其余 $count 台在线设备")
            } catch (e: Exception) {
                showMessage(e.message ?: "操作失败")
            }
        }
    }

    fun updateAutoBackup(cfg: AutoBackupConfig) {
        val currentSession = _state.value.session ?: return
        store.saveAutoBackupConfig(cfg, currentSession)
        AutoBackupWorker.schedule(getApplication(), cfg)
        _state.update { it.copy(autoBackup = store.loadAutoBackupConfig(currentSession)) }
    }

    fun triggerAutoBackupNow() {
        AutoBackupWorker.triggerNow(getApplication())
        showMessage("已在后台启动增量备份任务")
    }

    fun refreshLocalBackupStats() {
        val currentSession = _state.value.session
        viewModelScope.launch {
            val buckets = scanLocalMediaBuckets(getApplication(), _state.value.autoBackup.includeVideos)
            val count = backupDb.backedUpCount()
            val reloaded = store.loadAutoBackupConfig(currentSession)
            _state.update {
                it.copy(
                    localBuckets = buckets,
                    backedUpCount = count,
                    autoBackup = reloaded,
                )
            }
        }
    }

    fun setBiometricLock(enabled: Boolean) {
        store.biometricLockEnabled = enabled
        _state.update { it.copy(biometricLockEnabled = enabled) }
    }

    fun setThemeMode(mode: String) {
        store.themeMode = mode
        _state.update { it.copy(themeMode = mode) }
    }

    fun imageThumbUrl(imageId: String): String =
        currentApi()?.imageThumbUrl(imageId) ?: ""

    fun faceThumbUrl(faceId: String): String =
        currentApi()?.faceThumbUrl(faceId) ?: ""

    companion object {
        fun defaultDeviceName(): String {
            val brand = Build.MANUFACTURER?.trim()?.replaceFirstChar { it.uppercase() } ?: "Android"
            val model = Build.MODEL?.trim() ?: "Phone"
            return if (model.startsWith(brand, ignoreCase = true)) model else "$brand $model"
        }
    }
}
