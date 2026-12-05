import { lazy, Suspense, useEffect, useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  AlertCircle,
  ArrowLeft,
  ArrowRight,
  BookOpen,
  CheckCircle2,
  CloudUpload,
  Copy,
  Eraser,
  FolderInput,
  FolderPlus,
  Globe,
  GripVertical,
  History,
  LoaderCircle,
  Lock,
  Maximize2,
  PauseCircle,
  Play,
  Plus,
  RotateCcw,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { toast } from 'sonner';
import { useLayout } from '@/components/layout/layout-context';
import {
  Toolbar,
  ToolbarActions,
  ToolbarHeading,
} from '@/components/layout/page-toolbar';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardHeading,
  CardTitle,
  CardToolbar,
} from '@/components/ui/card';
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { StorageSelect } from '@/components/storage-select';
import { Label } from '@/components/ui/label';
import { Progress } from '@/components/ui/progress';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { AlbumDialog } from '@/features/albums/album-dialog';
import { LightboxDialog } from '@/features/gallery/lightbox-dialog';
import { buildAlbumTreeOptions } from '@/lib/albums-tree';
import {
  api,
  errorMessage,
  imageLink, isVideoFile, isMediaFile, mediaAccept, mediaLimits, limitSize, useSettings,
  SCENE_LABELS,
  sharingProblem,
  size,
  useMe,
  type Album,
  type Picture,
  type PictureScene,
} from '@/lib/api';
import { cn } from '@/lib/utils';
import {
  addPictureToAlbum,
  copyTextToClipboard,
  pictureHasAlbum,
} from '@/lib/image-actions';
import { BatchLinksPanel } from './batch-links-panel';
import { useStagedPreview } from './staged-preview';
import { useUploads, type UploadItem } from './upload-manager';

const UploadUsageGuide = lazy(() => import('./upload-usage-guide'));

const SLOT_MIME = 'application/x-piccove-upload-slot';

function BatchSlotCard({
  item,
  slotNumber,
  totalSlots,
  checked,
  isDuplicateInBatch,
  isDragOver,
  albums,
  movingId,
  onToggleCheck,
  onMoveOffset,
  onDragStartSlot,
  onDragOverSlot,
  onDropSlot,
  onDragEndSlot,
  onRemove,
  onOpenPreview,
  onMoveDuplicate,
}: {
  item: UploadItem;
  slotNumber: number;
  totalSlots: number;
  checked: boolean;
  isDuplicateInBatch: boolean;
  isDragOver: boolean;
  albums?: Album[];
  movingId: string | null;
  onToggleCheck: () => void;
  onMoveOffset: (delta: -1 | 1) => void;
  onDragStartSlot: (id: string) => void;
  onDragOverSlot: (id: string) => void;
  onDropSlot: (targetId: string, sourceIdFromTransfer?: string) => void;
  onDragEndSlot: () => void;
  onRemove: () => void;
  onOpenPreview: () => void;
  onMoveDuplicate: (targetAlbumId: string) => void;
}) {
  const localPreview = useStagedPreview(
    item.id,
    item.image ? undefined : item.file,
  );
  const previewSrc = item.image
    ? item.image.thumbnail_url || item.image.url
    : localPreview;

  const video = item.image ? item.image.media_kind === 'video' : !!item.file && isVideoFile(item.file);
  const isUploading = ['上传中', '服务器处理中', '核对结果'].includes(item.status);
  const canRemove = ['暂缓', '等待', '失败', '等待重试'].includes(item.status);

  const targetAlbumObj =
    item.targetAlbum !== 'all'
      ? albums?.find((a) => a.id === item.targetAlbum)
      : undefined;
  const canMoveDuplicate =
    item.status === '已存在' &&
    item.image &&
    targetAlbumObj &&
    !pictureHasAlbum(item.image, targetAlbumObj.id);

  return (
    <Card
      draggable
      onDragStart={(e) => {
        e.stopPropagation();
        e.dataTransfer.effectAllowed = 'move';
        e.dataTransfer.setData(SLOT_MIME, item.id);
        onDragStartSlot(item.id);
      }}
      onDragOver={(e) => {
        if (Array.from(e.dataTransfer.types).includes(SLOT_MIME)) {
          e.preventDefault();
          e.stopPropagation();
          e.dataTransfer.dropEffect = 'move';
          onDragOverSlot(item.id);
        }
      }}
      onDrop={(e) => {
        if (Array.from(e.dataTransfer.types).includes(SLOT_MIME)) {
          e.preventDefault();
          e.stopPropagation();
          onDropSlot(item.id, e.dataTransfer.getData(SLOT_MIME));
        }
      }}
      onDragEnd={onDragEndSlot}
      className={cn(
        'group overflow-hidden transition-all select-none',
        isDragOver && 'ring-2 ring-primary border-primary scale-[0.99]',
        item.image && checked
          ? 'border-primary/60 shadow-xs'
          : 'hover:border-primary/40',
      )}
    >
      {/* Thumbnail Area */}
      <div className="relative aspect-[4/3] bg-muted/60 overflow-hidden">
        <button
          type="button"
          onClick={onOpenPreview}
          disabled={!previewSrc && !video}
          className="cursor-pointer w-full h-full flex items-center justify-center focus-visible:outline-hidden"
          aria-label={`预览 ${item.name}`}
        >
          {previewSrc ? (
            <img
              src={previewSrc}
              alt={item.name}
              loading="lazy"
              decoding="async"
              className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
            />
          ) : (
            <div className="flex flex-col items-center gap-1.5 text-muted-foreground">
              {item.status === '失败' ? (
                <AlertCircle className="size-6 text-destructive" />
              ) : video ? <Play className="size-5" /> : (
                <LoaderCircle className="size-5 animate-spin" />
              )}
              <span className="text-[11px]">{item.status}</span>
            </div>
          )}
        </button>

        {video && <span className="pointer-events-none absolute bottom-2 end-2 rounded bg-black/70 px-2 py-0.5 text-xs text-white">▶ 视频</span>}
        {/* Top Overlay: Slot Order Badge + Selection Checkbox + Status Badge */}
        <div className="pointer-events-none absolute inset-x-2 top-2 z-10 flex flex-wrap items-start justify-between gap-1">
          <div className="pointer-events-auto flex items-center gap-1.5">
            {item.image && (
              <button
                type="button"
                role="checkbox"
                aria-checked={checked}
                aria-label={`勾选输出 ${item.name}`}
                onClick={(e) => {
                  e.stopPropagation();
                  onToggleCheck();
                }}
                className={cn(
                  'cursor-pointer flex size-6 shrink-0 items-center justify-center rounded-md border shadow-xs transition-colors',
                  checked
                    ? 'bg-primary border-primary text-primary-foreground'
                    : 'bg-background/90 backdrop-blur-xs border-border hover:border-primary',
                )}
              >
                {checked && (
                  <svg
                    viewBox="0 0 14 14"
                    className="size-3.5 fill-none stroke-current stroke-[2.2]"
                  >
                    <path d="M2.5 7.5L5.5 10.5L11.5 3.5" />
                  </svg>
                )}
              </button>
            )}
            <span
              title="按住拖拽可调整图片输出顺序"
              className="cursor-grab active:cursor-grabbing inline-flex items-center gap-0.5 rounded-md bg-zinc-900/80 text-white px-1.5 py-0.5 text-[11px] font-semibold tabular-nums backdrop-blur-xs"
            >
              <GripVertical className="size-3 opacity-75" />#{slotNumber}
            </span>
          </div>

          <div className="flex flex-wrap items-center justify-end gap-1 ms-auto">
            {isDuplicateInBatch && (
              <Badge size="xs" variant="warning">
                同批重复
              </Badge>
            )}
            <Badge
              size="xs"
              variant={
                item.status === '完成'
                  ? 'success'
                  : item.status === '已存在'
                    ? 'info'
                    : item.status === '失败'
                      ? 'destructive'
                      : item.status === '暂缓'
                        ? 'secondary'
                        : 'warning'
              }
              className={cn(
                item.status === '暂缓' &&
                  'bg-zinc-900/75 text-white border-0 backdrop-blur-xs',
              )}
            >
              {item.status === '暂缓' ? '待上传' : item.status}
            </Badge>

            {canRemove && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onRemove();
                }}
                aria-label={`移除 ${item.name}`}
                title="从本批移除"
                className="pointer-events-auto cursor-pointer flex size-6 shrink-0 items-center justify-center rounded-md bg-zinc-900/75 text-white hover:bg-destructive transition-colors"
              >
                <X className="size-3.5" />
              </button>
            )}
          </div>
        </div>

        {/* Bottom Progress Overlay during active upload */}
        {isUploading && (
          <div className="absolute inset-x-0 bottom-0 bg-background/90 backdrop-blur-xs px-2.5 py-1.5">
            <Progress value={item.progress} />
          </div>
        )}
      </div>

      {/* Card Footer: Name + Reorder Controls + Quick Copy */}
      <CardContent className="p-2.5 space-y-2 min-w-0">
        <div className="flex items-center justify-between gap-1.5 min-w-0">
          <p
            className="min-w-0 flex-1 text-xs font-medium text-mono truncate"
            title={item.name}
          >
            {item.name}
          </p>
          <span className="text-[11px] text-muted-foreground tabular-nums shrink-0">
            {item.image
              ? size(item.image.size_bytes)
              : item.file
                ? size(item.file.size)
                : ''}
          </span>
        </div>

        {item.error && (
          <p className="text-[11px] text-destructive leading-snug line-clamp-2 break-words">
            {item.error}
          </p>
        )}

        <div className="flex flex-wrap items-center justify-between gap-x-1.5 gap-y-1 pt-0.5">
          {/* Accessible Move Left / Right Buttons */}
          <div className="inline-flex items-center gap-0.5 shrink-0">
            <Button
              type="button"
              size="sm"
              mode="icon"
              variant="ghost"
              disabled={slotNumber <= 1}
              onClick={() => onMoveOffset(-1)}
              aria-label={`前移 ${item.name}`}
              title="向前移动一位"
              className="size-6"
            >
              <ArrowLeft className="size-3.5" />
            </Button>
            <Button
              type="button"
              size="sm"
              mode="icon"
              variant="ghost"
              disabled={slotNumber >= totalSlots}
              onClick={() => onMoveOffset(1)}
              aria-label={`后移 ${item.name}`}
              title="向后移动一位"
              className="size-6"
            >
              <ArrowRight className="size-3.5" />
            </Button>
            {(previewSrc || video) && (
              <Button
                type="button"
                size="sm"
                mode="icon"
                variant="ghost"
                onClick={onOpenPreview}
                aria-label={`放大查看 ${item.name}`}
                title="放大预览"
                className="size-6"
              >
                <Maximize2 className="size-3" />
              </Button>
            )}
          </div>

          {/* Quick Per-Image Copy Pills once uploaded */}
          {item.image && !sharingProblem(item.image) && (
            <div className="inline-flex items-center gap-1 shrink-0 ms-auto">
              {(
                [
                  ['url', 'URL'],
                  ['markdown', 'MD'],
                  ['bbcode', 'BB'],
                ] as const
              ).map(([fmt, label]) => (
                <button
                  key={fmt}
                  type="button"
                  onClick={() =>
                    void copyTextToClipboard(
                      imageLink(item.image!, fmt),
                      `${item.name} ${label} 已复制`,
                    )
                  }
                  className="cursor-pointer shrink-0 rounded border border-border bg-muted/50 hover:bg-primary/10 hover:border-primary/40 hover:text-primary px-1.5 py-0.5 text-[10.5px] leading-tight font-semibold transition-colors"
                >
                  {label}
                </button>
              ))}
            </div>
          )}

          {item.image && !item.image.is_public && (
            <Badge size="xs" variant="secondary" appearance="light" className="shrink-0 ms-auto">
              <Lock className="size-2.5" />
              私有
            </Badge>
          )}
        </div>

        {canMoveDuplicate && (
          <Button
            type="button"
            size="sm"
            variant="outline"
            className="w-full min-w-0 h-7 text-xs"
            disabled={movingId === item.id}
            onClick={() => onMoveDuplicate(targetAlbumObj.id)}
          >
            <FolderInput className="size-3.5 shrink-0" />
            <span className="truncate">移入「{targetAlbumObj.name}」</span>
          </Button>
        )}
      </CardContent>
    </Card>
  );
}

export function UploadPage() {
  const me = useMe();
  const client = useQueryClient();
  const { setUploadSheetOpen } = useLayout();
  const {
    queue,
    activeBatchId,
    startNewBatch,
    autoUpload,
    setAutoUpload,
    busy: uploading,
    retryAfter,
    stageFiles,
    updateStagedOptions,
    commitStaged,
    reorderBatch,
    clearStaged,
    upload,
    retryFailed,
    removePending,
    stopWaiting,
    ready: uploadsReady,
    storageError,
    updateImages,
  } = useUploads();

  const settings = useSettings();
  const limits = mediaLimits(settings.data);
  const [storageId, setStorageId] = useState<string>();
  const [targetAlbum, setTargetAlbum] = useState('all');
  const [targetScene, setTargetSceneState] = useState<PictureScene>(() => {
    try {
      const saved = localStorage.getItem('piccove.upload.default_scene');
      if (saved === 'album' || saved === 'hosting' || saved === 'both') return saved;
    } catch {
      // Ignore storage errors
    }
    return 'both';
  });
  const setTargetScene = (next: PictureScene) => {
    setTargetSceneState(next);
    try {
      localStorage.setItem('piccove.upload.default_scene', next);
    } catch {
      // Ignore storage errors
    }
  };
  const [targetPrivate, setTargetPrivate] = useState(false);
  const [stripMetadata, setStripMetadata] = useState(false);
  const [draggingExternal, setDraggingExternal] = useState(false);
  const [creatingAlbum, setCreatingAlbum] = useState(false);
  const [usageGuideOpen, setUsageGuideOpen] = useState(false);
  const [movingId, setMovingId] = useState<string | null>(null);

  // Drag-reorder state
  const [draggingSlotId, setDraggingSlotId] = useState<string | null>(null);
  const [dragOverSlotId, setDragOverSlotId] = useState<string | null>(null);

  // Unchecked slot IDs (by default every uploaded slot is checked, except duplicate image IDs in same batch)
  const [manualChecked, setManualChecked] = useState<Record<string, boolean>>({});

  // Lightbox for uploaded images & dialog preview for staged local files
  const [lightboxId, setLightboxId] = useState<string | null>(null);
  const [stagedPreviewItem, setStagedPreviewItem] = useState<UploadItem | null>(
    null,
  );
  const [stagedFullUrl, setStagedFullUrl] = useState<string | null>(null);

  const fileInputRef = useRef<HTMLInputElement>(null);
  const folderInputRef = useRef<HTMLInputElement>(null);

  const ownerId = me.data?.user.id || '';
  const albums = useQuery({
    queryKey: ['albums', ownerId],
    queryFn: () => api<Album[]>('/albums'),
  });
  const albumOptions = useMemo(
    () => buildAlbumTreeOptions(albums.data || []),
    [albums.data],
  );

  useEffect(() => {
    if (!stagedPreviewItem?.file) {
      setStagedFullUrl(null);
      return;
    }
    const url = URL.createObjectURL(stagedPreviewItem.file);
    setStagedFullUrl(url);
    return () => URL.revokeObjectURL(url);
  }, [stagedPreviewItem]);

  // Strictly sorted current batch items by `orderIndex`!
  const batchItems = useMemo(
    () =>
      queue
        .filter((item) => item.batchId === activeBatchId)
        .sort((a, b) => a.orderIndex - b.orderIndex || a.queuedAt - b.queuedAt),
    [queue, activeBatchId],
  );

  const otherQueueCount = queue.length - batchItems.length;
  const stagedItems = batchItems.filter(
    (i) => i.status === '暂缓' && !!i.file,
  );
  const firstStaged = stagedItems[0];
  const optionsHydrated = useRef(false);
  useEffect(() => {
    if (!uploadsReady || optionsHydrated.current) return;
    optionsHydrated.current = true;
    if (firstStaged) {
      setTargetAlbum(firstStaged.targetAlbum);
      setStorageId(firstStaged.storageId);
      if (firstStaged.targetScene) setTargetSceneState(firstStaged.targetScene);
      setTargetPrivate(!!firstStaged.targetPrivate);
      setStripMetadata(!!firstStaged.stripMetadata);
    }
  }, [uploadsReady, firstStaged]);

  const stagedTotalBytes = stagedItems.reduce(
    (sum, i) => sum + (i.file?.size || 0),
    0,
  );
  const uploadedBatchItems = batchItems.filter((i) => !!i.image);
  const waitingBatchCount = batchItems.filter((i) => i.status === '等待').length;
  const retryableBatchCount = batchItems.filter(
    (i) => ['失败', '等待重试'].includes(i.status) && !!i.file,
  ).length;

  // Detect duplicate hashes/image IDs inside current batch to gently warn user & default-dedupe selection
  const { duplicateSlotIds, effectiveCheckedSlotIds } = useMemo(() => {
    const seenHashes = new Set<string>();
    const seenImageIds = new Set<string>();
    const dupes = new Set<string>();
    const checkedIds = new Set<string>();

    for (const item of batchItems) {
      const key = item.image?.id || (item.hash ? `h:${item.hash}` : null);
      if (key) {
        if (seenHashes.has(key)) {
          dupes.add(item.id);
        } else {
          seenHashes.add(key);
        }
      }
      if (item.image) {
        const isRepeatImg = seenImageIds.has(item.image.id);
        seenImageIds.add(item.image.id);
        const explicit = manualChecked[item.id];
        const isChecked = explicit !== undefined ? explicit : !isRepeatImg;
        if (isChecked) {
          checkedIds.add(item.id);
        }
      }
    }
    return { duplicateSlotIds: dupes, effectiveCheckedSlotIds: checkedIds };
  }, [batchItems, manualChecked]);

  // Ordered Picture[] strictly following `batchItems` slot order!
  const selectedOrderedPictures = useMemo(
    () =>
      batchItems.flatMap((item) =>
        item.image && effectiveCheckedSlotIds.has(item.id) ? [item.image] : [],
      ),
    [batchItems, effectiveCheckedSlotIds],
  );

  const uploadedLightboxPictures = useMemo(
    () => batchItems.flatMap((item) => (item.image ? [item.image] : [])),
    [batchItems],
  );

  function handleIncomingFiles(files: FileList | File[]) {
    if (autoUpload) {
      upload(files, targetAlbum, targetPrivate, stripMetadata, true, storageId, targetScene);
    } else {
      void stageFiles(files, targetAlbum, targetPrivate, stripMetadata, storageId, targetScene);
    }
  }

  const incomingRef = useRef(handleIncomingFiles);
  incomingRef.current = handleIncomingFiles;

  // Paste handler (`Ctrl+V`)
  useEffect(() => {
    const onPaste = (event: ClipboardEvent) => {
      const target = event.target;
      if (
        target instanceof Element &&
        target.closest(
          'input, textarea, [contenteditable="true"], [role="dialog"], [role="alertdialog"]',
        )
      ) {
        return;
      }
      if (
        document.querySelector('[role="dialog"], [role="alertdialog"]') ||
        !event.clipboardData?.files.length
      ) {
        return;
      }
      event.preventDefault();
      incomingRef.current(event.clipboardData.files);
    };
    document.addEventListener('paste', onPaste);
    return () => document.removeEventListener('paste', onPaste);
  }, []);

  // `Ctrl/Cmd + Enter` shortcut to start uploading staged items
  const commitRef = useRef(() => {
    if (stagedItems.length > 0) {
      commitStaged(targetAlbum, targetPrivate, stripMetadata, storageId, targetScene);
    }
  });
  commitRef.current = () => {
    if (stagedItems.length > 0) {
      commitStaged(targetAlbum, targetPrivate, stripMetadata, storageId, targetScene);
    }
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
        if (document.querySelector('[role="dialog"], [role="alertdialog"]')) {
          return;
        }
        event.preventDefault();
        commitRef.current();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  function moveSlotByOffset(itemId: string, delta: -1 | 1) {
    const ids = batchItems.map((i) => i.id);
    const idx = ids.indexOf(itemId);
    const nextIdx = idx + delta;
    if (idx < 0 || nextIdx < 0 || nextIdx >= ids.length) return;
    const copy = [...ids];
    const [moved] = copy.splice(idx, 1);
    copy.splice(nextIdx, 0, moved);
    reorderBatch(activeBatchId, copy);
  }

  function handleDropSlot(targetId: string, sourceIdFromTransfer?: string) {
    const sourceId = sourceIdFromTransfer || draggingSlotId;
    setDraggingSlotId(null);
    setDragOverSlotId(null);
    if (!sourceId || sourceId === targetId) return;
    const ids = batchItems.map((i) => i.id);
    const fromIdx = ids.indexOf(sourceId);
    const toIdx = ids.indexOf(targetId);
    if (fromIdx < 0 || toIdx < 0) return;
    const copy = [...ids];
    const [moved] = copy.splice(fromIdx, 1);
    copy.splice(toIdx, 0, moved);
    reorderBatch(activeBatchId, copy);
  }

  async function moveDuplicateToTarget(
    itemId: string,
    picture: Picture,
    destAlbumId: string,
  ) {
    setMovingId(itemId);
    try {
      const updated = await addPictureToAlbum(picture, destAlbumId, client);
      updateImages([updated]);
      toast.success('已加入目标相册');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setMovingId(null);
    }
  }

  return (
    <div
      className="container space-y-6 pb-16"
      onDragOver={(e) => {
        if (Array.from(e.dataTransfer.types).includes('Files')) {
          e.preventDefault();
          setDraggingExternal(true);
        }
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
          setDraggingExternal(false);
        }
      }}
      onDrop={(e) => {
        if (Array.from(e.dataTransfer.types).includes('Files')) {
          e.preventDefault();
          setDraggingExternal(false);
          if (e.dataTransfer.files.length > 0) {
            handleIncomingFiles(e.dataTransfer.files);
          }
        }
      }}
    >
      <Toolbar>
        <ToolbarHeading
          title="上传图片"
          description="选图先入暂缓区预览与拖拽排序，并发上传后严格按你排定的顺序输出各格式外链"
          badge={
            batchItems.length > 0 ? (
              <Badge variant="primary" appearance="light" size="sm">
                当前批次 {batchItems.length} 张
              </Badge>
            ) : undefined
          }
        />
        <ToolbarActions>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => setUsageGuideOpen(true)}
          >
            <BookOpen className="size-3.5" />
            使用说明
          </Button>
          <div className="inline-flex items-center gap-2 rounded-lg border border-border bg-card px-3 py-1.5">
            <Label htmlFor="auto-upload-switch" className="text-xs cursor-pointer">
              选图后自动上传
            </Label>
            <Switch
              id="auto-upload-switch"
              size="sm"
              checked={autoUpload}
              onCheckedChange={setAutoUpload}
            />
          </div>

          {batchItems.length > 0 && !uploading && stagedItems.length === 0 && (
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                startNewBatch();
                setManualChecked({});
              }}
            >
              <Sparkles />
              开启新批次
            </Button>
          )}

          {otherQueueCount > 0 && (
            <Button
              variant="outline"
              size="sm"
              onClick={() => setUploadSheetOpen(true)}
            >
              <History />
              历史队列（{otherQueueCount}）
            </Button>
          )}
        </ToolbarActions>
      </Toolbar>

      {storageError && (
        <div
          role="alert"
          className="rounded-xl border border-amber-500/30 bg-amber-500/10 px-4 py-2.5 text-xs text-amber-700 dark:text-amber-400"
        >
          {storageError}
        </div>
      )}

      {/* Stage 1: Dropzone & Batch Target Strategy Card */}
      <Card
        className={cn(
          'transition-all',
          draggingExternal && 'ring-2 ring-primary border-primary bg-primary/5',
        )}
      >
        <CardContent className="p-5 sm:p-6 space-y-5">
          <div
            role="button"
            tabIndex={0}
            aria-label="点击或拖拽选择待上传图片，支持直接粘贴"
            onClick={() => fileInputRef.current?.click()}
            onKeyDown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                fileInputRef.current?.click();
              }
            }}
            className={cn(
              'cursor-pointer rounded-xl border-2 border-dashed p-6 sm:py-9 flex flex-col items-center justify-center text-center gap-3 transition-colors',
              draggingExternal
                ? 'border-primary bg-primary/8'
                : 'border-border hover:border-primary/50 hover:bg-muted/30',
            )}
          >
            <span className="flex size-13 items-center justify-center rounded-2xl bg-primary/10 text-primary shadow-2xs">
              <CloudUpload className="size-6.5" />
            </span>
            <div className="space-y-1">
              <h2 className="text-base font-semibold text-mono">
                {autoUpload
                  ? '拖拽、点击选图或 Ctrl+V 粘贴（已开启自动立即上传）'
                  : '拖拽图片/文件夹到此处、点击选图或直接 Ctrl+V 粘贴'}
              </h2>
              <p className="text-xs text-muted-foreground">
                JPEG / PNG / WebP / GIF · 单张最大 {limitSize(limits.imageBytes)}
                {limits.videoEnabled && ` · MP4 / MOV / WebM · 单个最大 ${limitSize(limits.videoBytes)}`}
              </p>
            </div>
            <div
              className="flex flex-wrap items-center justify-center gap-2.5 pt-1"
              onClick={(e) => e.stopPropagation()}
            >
              <Button
                type="button"
                size="sm"
                disabled={!uploadsReady}
                onClick={() => fileInputRef.current?.click()}
              >
                <Plus />
                {limits.videoEnabled ? (batchItems.length ? '继续添加文件' : '选择图片或视频') : (batchItems.length ? '继续添加图片' : '选择图片')}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={!uploadsReady}
                onClick={() => folderInputRef.current?.click()}
              >
                选择整个文件夹
              </Button>
            </div>
            <input
              ref={fileInputRef}
              hidden
              type="file"
              multiple
              accept={mediaAccept(limits.videoEnabled)}
              onChange={(e) => {
                if (e.target.files) {
                  handleIncomingFiles(e.target.files);
                  e.currentTarget.value = '';
                }
              }}
            />
            <input
              ref={folderInputRef}
              hidden
              type="file"
              multiple
              {...{ webkitdirectory: '' }}
              onChange={(e) => {
                if (e.target.files) {
                  handleIncomingFiles(
                    Array.from(e.target.files).filter(isMediaFile),
                  );
                  e.currentTarget.value = '';
                }
              }}
            />
          </div>

          {/* Upload Strategy Bar + Prominent Start Upload Button */}
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <div className="flex flex-wrap items-center gap-2.5">
              <StorageSelect upload value={storageId} onChange={id => {
                setStorageId(id); updateStagedOptions(targetAlbum, targetPrivate, stripMetadata, id, targetScene);
              }} />
              {/* Scene Default Selector */}
              <Select
                value={targetScene}
                onValueChange={(val) => {
                  const next = val as PictureScene;
                  setTargetScene(next);
                  updateStagedOptions(targetAlbum, targetPrivate, stripMetadata, storageId, next);
                }}
              >
                <SelectTrigger aria-label="上传默认场景" size="sm" className="w-[128px]">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="both">{SCENE_LABELS.both}</SelectItem>
                  <SelectItem value="album">{SCENE_LABELS.album}</SelectItem>
                  <SelectItem value="hosting">{SCENE_LABELS.hosting}</SelectItem>
                </SelectContent>
              </Select>
              {/* Album Selector + Quick New Album */}
              <div className="flex items-center gap-1.5">
                <Select
                  value={targetAlbum}
                  onValueChange={(val) => {
                    setTargetAlbum(val);
                    updateStagedOptions(val, targetPrivate, stripMetadata, storageId, targetScene);
                  }}
                >
                  <SelectTrigger
                    aria-label="上传到相册"
                    size="sm"
                    className="w-[185px]"
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="all">不放入相册</SelectItem>
                    {albumOptions.map(({ album, pathLabel }) => (
                      <SelectItem key={album.id} value={album.id}>
                        {pathLabel}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                <Button
                  type="button"
                  size="sm"
                  mode="icon"
                  variant="outline"
                  title="快速新建相册"
                  aria-label="快速新建相册"
                  onClick={() => setCreatingAlbum(true)}
                  className="size-8"
                >
                  <FolderPlus className="size-3.5" />
                </Button>
              </div>

              {/* Public / Private Segmented Control */}
              <div
                role="group"
                aria-label="上传可见性"
                className="inline-flex h-8 items-center rounded-lg border border-input bg-muted/50 p-0.5 text-xs"
              >
                <button
                  type="button"
                  onClick={() => {
                    setTargetPrivate(false);
                    updateStagedOptions(targetAlbum, false, stripMetadata, storageId, targetScene);
                  }}
                  className={cn(
                    'cursor-pointer inline-flex items-center gap-1 rounded-md px-2.5 py-1 font-medium transition-colors',
                    !targetPrivate
                      ? 'bg-background text-mono shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <Globe className="size-3.5" />
                  公开外链
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setTargetPrivate(true);
                    updateStagedOptions(targetAlbum, true, stripMetadata, storageId, targetScene);
                  }}
                  className={cn(
                    'cursor-pointer inline-flex items-center gap-1 rounded-md px-2.5 py-1 font-medium transition-colors',
                    targetPrivate
                      ? 'bg-background text-mono shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <Lock className="size-3.5" />
                  私有保存
                </button>
              </div>

              {/* Strip EXIF Privacy Toggle */}
              <button
                type="button"
                aria-pressed={stripMetadata}
                onClick={() => {
                  const next = !stripMetadata;
                  setStripMetadata(next);
                  updateStagedOptions(targetAlbum, targetPrivate, next, storageId, targetScene);
                }}
                title="上传时自动剥离图片中的 EXIF 拍摄参数与 GPS 定位元数据"
                className={cn(
                  'cursor-pointer inline-flex h-8 items-center gap-1.5 rounded-lg border px-3 text-xs font-medium transition-colors',
                  stripMetadata
                    ? 'border-primary bg-primary/10 text-primary'
                    : 'border-input bg-muted/40 text-muted-foreground hover:text-foreground',
                )}
              >
                <Eraser className="size-3.5" />
                去隐私信息
              </button>
            </div>

            {/* Staging Action Controls */}
            {stagedItems.length > 0 && (
              <div className="flex flex-wrap items-center gap-2 ms-auto">
                <span className="text-xs text-muted-foreground tabular-nums">
                  暂缓 {stagedItems.length} 张（{size(stagedTotalBytes)}）
                </span>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  onClick={() => clearStaged(activeBatchId)}
                >
                  <Trash2 className="size-3.5" />
                  清空暂缓
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="primary"
                  disabled={retryAfter > Date.now()}
                  onClick={() =>
                    commitStaged(targetAlbum, targetPrivate, stripMetadata, storageId, targetScene)
                  }
                >
                  <CloudUpload />
                  开始上传（{stagedItems.length} 张）
                </Button>
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Stage 2: Current Batch Thumbnail & Drag-Sort Canvas */}
      {batchItems.length > 0 && (
        <Card>
          <CardHeader>
            <CardHeading>
              <CardTitle className="flex items-center gap-2">
                本批图片画布
                <Badge size="xs" variant="secondary" appearance="light">
                  已传 {uploadedBatchItems.length} / {batchItems.length}
                </Badge>
              </CardTitle>
              <CardDescription>
                按住卡片拖拽或点击箭头即可调整 `#1 → #{batchItems.length}` 顺序；上传前与上传后调序均会实时同步下方链接顺序
              </CardDescription>
            </CardHeading>

            <CardToolbar>
              {uploading && waitingBatchCount > 0 && (
                <Button size="sm" variant="outline" onClick={stopWaiting}>
                  <PauseCircle />
                  暂停后续（{waitingBatchCount}）
                </Button>
              )}
              {retryableBatchCount > 0 && (
                <Button
                  size="sm"
                  variant="primary"
                  disabled={uploading || retryAfter > Date.now()}
                  onClick={retryFailed}
                >
                  <RotateCcw />
                  重试未完成（{retryableBatchCount}）
                </Button>
              )}
              {uploadedBatchItems.length > 0 && (
                <>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      const next: Record<string, boolean> = {};
                      for (const item of uploadedBatchItems) {
                        next[item.id] = true;
                      }
                      setManualChecked(next);
                    }}
                  >
                    <CheckCircle2 />
                    全选已传
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      const next: Record<string, boolean> = {};
                      for (const item of uploadedBatchItems) {
                        next[item.id] = !effectiveCheckedSlotIds.has(item.id);
                      }
                      setManualChecked(next);
                    }}
                  >
                    反选
                  </Button>
                </>
              )}
            </CardToolbar>
          </CardHeader>

          <CardContent>
            <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5 gap-4">
              {batchItems.map((item, index) => (
                <BatchSlotCard
                  key={item.id}
                  item={item}
                  slotNumber={index + 1}
                  totalSlots={batchItems.length}
                  checked={effectiveCheckedSlotIds.has(item.id)}
                  isDuplicateInBatch={duplicateSlotIds.has(item.id)}
                  isDragOver={
                    dragOverSlotId === item.id && draggingSlotId !== item.id
                  }
                  albums={albums.data}
                  movingId={movingId}
                  onToggleCheck={() =>
                    setManualChecked((prev) => ({
                      ...prev,
                      [item.id]: !effectiveCheckedSlotIds.has(item.id),
                    }))
                  }
                  onMoveOffset={(delta) => moveSlotByOffset(item.id, delta)}
                  onDragStartSlot={(id) => setDraggingSlotId(id)}
                  onDragOverSlot={(id) => setDragOverSlotId(id)}
                  onDropSlot={(id, src) => handleDropSlot(id, src)}
                  onDragEndSlot={() => {
                    setDraggingSlotId(null);
                    setDragOverSlotId(null);
                  }}
                  onRemove={() => removePending(item.id)}
                  onOpenPreview={() => {
                    if (item.image) {
                      setLightboxId(item.image.id);
                    } else if (item.file) {
                      setStagedPreviewItem(item);
                    }
                  }}
                  onMoveDuplicate={(destId) =>
                    void moveDuplicateToTarget(item.id, item.image!, destId)
                  }
                />
              ))}
            </div>
          </CardContent>
        </Card>
      )}

      {/* Stage 3: Inline Multi-Format Batch Output Panel (Zero Modal!) */}
      {uploadedBatchItems.length > 0 && (
        <Card>
          <CardHeader>
            <CardHeading>
              <CardTitle className="flex items-center gap-2">
                <Copy className="size-4 text-primary" />
                批量外链与论坛嵌入代码
              </CardTitle>
              <CardDescription>
                当前已勾选 {selectedOrderedPictures.length} 张图片，严格按上方卡位序号输出
              </CardDescription>
            </CardHeading>
          </CardHeader>
          <CardContent>
            {selectedOrderedPictures.length === 0 ? (
              <p className="py-6 text-center text-sm text-muted-foreground">
                请在上方画布勾选至少一张已上传的图片以生成对应外链代码
              </p>
            ) : (
              <BatchLinksPanel
                pictures={selectedOrderedPictures}
                onPreviewPicture={(pic) => setLightboxId(pic.id)}
                onSwapPictures={(firstPicId, secondPicId) => {
                  const slotA = batchItems.find(
                    (i) =>
                      i.image?.id === firstPicId &&
                      effectiveCheckedSlotIds.has(i.id),
                  );
                  const slotB = batchItems.find(
                    (i) =>
                      i.image?.id === secondPicId &&
                      effectiveCheckedSlotIds.has(i.id),
                  );
                  if (!slotA || !slotB || slotA.id === slotB.id) return;
                  const ids = batchItems.map((i) => i.id);
                  const idxA = ids.indexOf(slotA.id);
                  const idxB = ids.indexOf(slotB.id);
                  if (idxA < 0 || idxB < 0) return;
                  const copy = [...ids];
                  [copy[idxA], copy[idxB]] = [copy[idxB], copy[idxA]];
                  reorderBatch(activeBatchId, copy);
                }}
              />
            )}
          </CardContent>
        </Card>
      )}

      {/* Uploaded Images Lightbox */}
      <LightboxDialog
        items={uploadedLightboxPictures}
        activeId={lightboxId}
        onSelectId={setLightboxId}
      />

      {/* Local Staged Full-Resolution Preview Dialog */}
      <Dialog
        open={!!stagedPreviewItem}
        onOpenChange={(open) => {
          if (!open) setStagedPreviewItem(null);
        }}
      >
        <DialogContent className="sm:max-w-3xl">
          <DialogHeader>
            <DialogTitle className="truncate">
              待上传预览 · {stagedPreviewItem?.name}
            </DialogTitle>
          </DialogHeader>
          {stagedFullUrl && (
            <div className="flex items-center justify-center max-h-[75dvh] overflow-hidden rounded-xl bg-muted/50 p-2">
              {stagedPreviewItem?.file && isVideoFile(stagedPreviewItem.file)
                ? <video src={stagedFullUrl} controls playsInline className="max-h-[70dvh] max-w-full" />
                : <img src={stagedFullUrl} alt={stagedPreviewItem?.name || ''} className="max-h-[70dvh] max-w-full object-contain" />}
            </div>
          )}
        </DialogContent>
      </Dialog>

      <AlbumDialog
        open={creatingAlbum}
        allAlbums={albums.data}
        onClose={() => setCreatingAlbum(false)}
        onSaved={(created) => {
          setTargetAlbum(created.id);
          updateStagedOptions(created.id, targetPrivate, stripMetadata, storageId, targetScene);
        }}
      />

      {usageGuideOpen && (
        <Suspense fallback={null}>
          <UploadUsageGuide
            open={usageGuideOpen}
            onOpenChange={setUsageGuideOpen}
          />
        </Suspense>
      )}
    </div>
  );
}
