import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowLeft,
  ArrowRight,
  CalendarDays,
  Clock,
  CloudUpload,
  Copy,
  Download,
  Eraser,
  FileEdit,
  Film,
  FolderInput,
  FolderOutput,
  FolderPlus,
  Globe,
  Grid2x2,
  Grid3x3,
  Images,
  Info,
  Lock,
  MoreHorizontal,
  QrCode,
  Search,
  Share2,
  Sparkles,
  Star,
  Trash2,
  X,
} from 'lucide-react';
import { Link, useSearchParams } from 'react-router-dom';
import { toast } from 'sonner';
import { useLayout } from '@/components/layout/layout-context';
import {
  Toolbar,
  ToolbarActions,
  ToolbarHeading,
} from '@/components/layout/page-toolbar';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from '@/components/ui/context-menu';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Skeleton } from '@/components/ui/skeleton';
import { AlbumDialog } from '@/features/albums/album-dialog';
import { useUploads } from '@/features/uploads/upload-manager';
import { buildAlbumTreeOptions, getAlbumBreadcrumbs } from '@/lib/albums-tree';
import {
  AI_CATEGORY_LABELS,
  api,
  canUseAiReference,
  errorMessage,
  imageLink,
  latestPictures,
  REVIEW_LABELS,
  reviewBadgeVariant,
  SCENE_LABELS,
  sharingProblem,
  size,
  useMe, useSettings, mediaLimits, mediaAccept, isMediaFile, formatDuration,
  type Album,
  type BatchImageResult,
  type Page,
  type Picture,
  type PictureScene,
  type TimelineDayBucket,
} from '@/lib/api';
import { cn } from '@/lib/utils';
import { ImageDetailSheet } from './image-detail-sheet';
import { AdminStorageFilter } from '@/components/storage-select';
import { LightboxDialog } from './lightbox-dialog';
import {
  copyTextToClipboard,
  downloadZipArchive,
  setPictureFavorite,
  trashPictures,
} from '@/lib/image-actions';
import { LinksDialog } from './links-dialog';
import { AlbumShareDialog } from '@/features/albums/album-share-dialog';
import { MySharesDialog } from './my-shares-dialog';
import { ShareQrDialog } from './share-qr-dialog';
import {
  BatchRenameDialog,
  BatchTakenAtDialog,
  TimelineDateScrubber,
} from './gallery-batch-dialogs';

const EMPTY_PICTURES: Picture[] = [];

function toLocalDayKey(iso?: string | null): string {
  if (!iso) return '未知日期';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '未知日期';
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

function formatDayHeading(dayKey: string): string {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(dayKey)) return dayKey;
  const [y, m, d] = dayKey.split('-').map(Number);
  const target = new Date(y, m - 1, d);
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const diffDays = Math.round((today.getTime() - target.getTime()) / 86_400_000);
  const weekday = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'][
    target.getDay()
  ];
  const sameYear = y === today.getFullYear();
  const base = sameYear ? `${m}月${d}日 ${weekday}` : `${y}年${m}月${d}日 ${weekday}`;
  if (diffDays === 0) return `今天 · ${base}`;
  if (diffDays === 1) return `昨天 · ${base}`;
  return base;
}

function dayKeyToUtcRange(dayKey: string): { from: string; to: string } | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(dayKey)) return null;
  const [y, m, d] = dayKey.split('-').map(Number);
  const start = new Date(y, m - 1, d, 0, 0, 0, 0);
  const end = new Date(y, m - 1, d + 1, 0, 0, 0, 0);
  return { from: start.toISOString(), to: end.toISOString() };
}

function pictureInAlbum(item: Picture, albumId: string): boolean {
  if (item.album_ids && item.album_ids.length > 0) {
    return item.album_ids.includes(albumId);
  }
  return item.album_id === albumId;
}

function cleanGalleryParams(params: URLSearchParams) {
  const next = new URLSearchParams(params);
  const album = (next.get('album') || 'all').toLowerCase();
  const defaultView = album === 'all' ? 'timeline' : 'grid';
  const defaults = {
    album: 'all',
    scene: 'all',
    media_kind: 'all',
    visibility: 'all',
    storage_id: 'all',
    view: defaultView,
    sort: 'created',
    q: '',
    date: '',
    ai_category: '',
    location: '',
    person_id: '',
    person_name: '',
    place_path: '',
  };
  for (const [key, value] of Object.entries(defaults)) {
    if (!next.get(key) || next.get(key) === value) next.delete(key);
  }
  const scene = next.get('scene');
  if (scene && scene !== 'album' && scene !== 'hosting') next.delete('scene');
  const mediaKind = next.get('media_kind');
  if (mediaKind && mediaKind !== 'image' && mediaKind !== 'video') next.delete('media_kind');
  const lightbox = next.get('lightbox');
  if (lightbox && !/^[0-9a-f-]{36}$/i.test(lightbox)) next.delete('lightbox');
  if (!next.has('person_id')) next.delete('person_name');
  if (next.get('favorite') !== 'true') next.delete('favorite');
  const page = Number(next.get('page'));
  if (Number.isSafeInteger(page) && page > 1) next.set('page', String(page));
  else next.delete('page');
  return next;
}

export function GalleryPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const albumParam = (searchParams.get('album') || 'all').toLowerCase();
  const rawScene = searchParams.get('scene');
  const sceneParam: 'all' | 'album' | 'hosting' =
    rawScene === 'album' || rawScene === 'hosting' ? rawScene : 'all';
  const rawMediaKind = searchParams.get('media_kind');
  const mediaKindParam: 'all' | 'image' | 'video' =
    rawMediaKind === 'image' || rawMediaKind === 'video' ? rawMediaKind : 'all';
  const lightboxParam = searchParams.get('lightbox') || '';
  const storageId = searchParams.get('storage_id') || '';
  const dateParam = searchParams.get('date') || '';
  const aiCategoryParam = searchParams.get('ai_category') || '';
  const locationParam = searchParams.get('location') || '';
  const personIdParam = searchParams.get('person_id') || '';
  const personName = searchParams.get('person_name') || '未命名人物';
  const placePathParam = searchParams.get('place_path') || '';
  const archiveFilters = Object.entries({ date: '日期', ai_category: 'AI 分类', location: '地点', person_id: '人物', place_path: '拍摄地点' })
    .filter(([key]) => searchParams.get(key));

  const requestedPage = Number(searchParams.get('page'));
  const page = Number.isSafeInteger(requestedPage) && requestedPage > 1 ? requestedPage : 1;
  const debouncedQuery = searchParams.get('q') || '';
  const visibilityFilter = searchParams.get('visibility') || 'all';
  const viewMode = searchParams.get('view') || (albumParam === 'all' ? 'timeline' : 'grid');
  const sort = searchParams.get('sort') || 'created';
  const favorite = searchParams.get('favorite') === 'true';
  const hasFilters = !!storageId || !!debouncedQuery || sceneParam !== 'all' || mediaKindParam !== 'all' || visibilityFilter !== 'all' || favorite || archiveFilters.length > 0;
  const [searchInput, setSearchInput] = useState(debouncedQuery);
  const searchRef = useRef<HTMLInputElement>(null);
  const searchTimer = useRef<number | undefined>(undefined);
  const paramsRef = useRef(searchParams);
  paramsRef.current = searchParams;
  const changeFilters = useCallback((changes: Record<string, string>, replace = false) => {
    const next = new URLSearchParams(paramsRef.current);
    next.delete('page');
    for (const [key, value] of Object.entries(changes)) next.set(key, value);
    const clean = cleanGalleryParams(next);
    if (clean.toString() !== paramsRef.current.toString()) {
      paramsRef.current = clean;
      setSearchParams(clean, { replace });
    }
  }, [setSearchParams]);

  function changeSearch(value: string) {
    setSearchInput(value);
    window.clearTimeout(searchTimer.current);
    searchTimer.current = window.setTimeout(() => changeFilters({ q: value.trim() }, true), 250);
  }
  useEffect(() => {
    setSearchInput(debouncedQuery);
    return () => window.clearTimeout(searchTimer.current);
  }, [debouncedQuery]);
  useEffect(() => {
    const clean = cleanGalleryParams(searchParams);
    if (clean.toString() !== searchParams.toString()) setSearchParams(clean, { replace: true });
  }, [searchParams, setSearchParams]);

  const [uploadAlbum, setUploadAlbum] = useState(albumParam);
  const [uploadPrivate, setUploadPrivate] = useState(false);
  const [uploadStripMeta, setUploadStripMeta] = useState(false);
  const [picking, setPicking] = useState(false);
  const [dragging, setDragging] = useState(false);

  const [selected, setSelected] = useState<string[]>([]);
  const lastClickedIdx = useRef<number | null>(null);

  const [lightboxId, setLightboxId] = useState<string | null>(null);
  const [inspecting, setInspecting] = useState<Picture | null>(null);
  const [inspectShares, setInspectShares] = useState(false);
  const [mySharesOpen, setMySharesOpen] = useState(false);
  const [albumShareOpen, setAlbumShareOpen] = useState(false);
  const [copying, setCopying] = useState<Picture[]>([]);
  const [qrPicture, setQrPicture] = useState<Picture | null>(null);
  const [deleting, setDeleting] = useState<Picture[]>([]);
  const [movingOpen, setMovingOpen] = useState(false);
  const [moveTarget, setMoveTarget] = useState('none');
  const [keepExistingAlbums, setKeepExistingAlbums] = useState(false);
  const [creatingAlbum, setCreatingAlbum] = useState(false);
  const [batchTakenAtOpen, setBatchTakenAtOpen] = useState(false);
  const [batchRenameOpen, setBatchRenameOpen] = useState(false);
  const [busyAction, setBusyAction] = useState(false);
  const [zipping, setZipping] = useState(false);
  const [loadingDayKey, setLoadingDayKey] = useState<string | null>(null);

  const fileInputRef = useRef<HTMLInputElement>(null);
  const folderInputRef = useRef<HTMLInputElement>(null);

  const me = useMe();
  const settings = useSettings();
  const limits = mediaLimits(settings.data);
  const client = useQueryClient();
  const { setUploadSheetOpen } = useLayout();
  const {
    queue,
    busy: uploading,
    upload,
    removeImage,
    ready: uploadsReady,
    storageError,
    updateImages,
  } = useUploads();

  useEffect(() => {
    setPicking(false);
    setUploadAlbum(albumParam);
  }, [albumParam, dateParam, aiCategoryParam, locationParam, personIdParam, placePathParam]);

  useEffect(() => {
    setSelected([]);
    lastClickedIdx.current = null;
  }, [albumParam, sceneParam, mediaKindParam, dateParam, aiCategoryParam, locationParam, personIdParam, placePathParam, debouncedQuery, visibilityFilter, viewMode, sort, favorite, page, storageId]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey ||
          (event.target instanceof Element && event.target.closest('input,textarea,select,[contenteditable="true"]')) ||
          document.querySelector('[role="dialog"],[role="alertdialog"],[role="menu"],[role="listbox"]:not([data-state="closed"])')) return;
      if (event.key === 'Escape') {
        setSelected([]);
        lastClickedIdx.current = null;
      } else if (event.key === '/') {
        event.preventDefault();
        searchRef.current?.focus();
      }
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, []);

  const invalidAlbum =
    albumParam !== 'all' &&
    !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(
      albumParam,
    );

  const ownerId = me.data?.user.id || '';
  const albums = useQuery({
    queryKey: ['albums', ownerId],
    queryFn: () => api<Album[]>('/albums'),
  });
  const albumOptions = useMemo(
    () => buildAlbumTreeOptions(albums.data || []),
    [albums.data],
  );
  const albumBreadcrumbs = useMemo(
    () =>
      albumParam !== 'all'
        ? getAlbumBreadcrumbs(albums.data || [], albumParam)
        : [],
    [albums.data, albumParam],
  );

  const queryParams = new URLSearchParams();
  queryParams.set('page', String(page));
  if (albumParam !== 'all' && !picking) {
    queryParams.set('album_id', albumParam);
  }
  if (sceneParam !== 'all' && !picking) {
    queryParams.set('scene', sceneParam);
  }
  if (mediaKindParam !== 'all') {
    queryParams.set('media_kind', mediaKindParam);
  }
  if (debouncedQuery) {
    queryParams.set('q', debouncedQuery);
  }
  if (visibilityFilter === 'public') {
    queryParams.set('is_public', 'true');
  } else if (visibilityFilter === 'private') {
    queryParams.set('is_public', 'false');
  }
  queryParams.set('sort', viewMode === 'timeline' ? 'timeline' : sort);
  if (storageId && me.data?.user.is_admin) queryParams.set('storage_id', storageId);
  if (favorite) queryParams.set('favorite', 'true');
  const dayRange = dateParam ? dayKeyToUtcRange(dateParam) : null;
  if (dayRange) {
    queryParams.set('date_from', dayRange.from);
    queryParams.set('date_to', dayRange.to);
  }
  if (aiCategoryParam) {
    queryParams.set('ai_category', aiCategoryParam);
  }
  if (locationParam) {
    queryParams.set('location', locationParam);
  }
  if (personIdParam) queryParams.set('person_id', personIdParam);
  if (placePathParam) queryParams.set('place_path', placePathParam);

  const images = useQuery({
    queryKey: [
      'images',
      ownerId,
      false,
      picking ? 'all' : albumParam,
      picking ? 'all' : sceneParam,
      mediaKindParam,
      page,
      debouncedQuery,
      visibilityFilter,
      viewMode,
      sort,
      favorite,
      dateParam,
      aiCategoryParam,
      locationParam,
      personIdParam,
      placePathParam, storageId,
    ],
    enabled: !invalidAlbum,
    queryFn: () => api<Page<Picture>>(`/images?${queryParams.toString()}`),
    refetchInterval: (q) =>
      q.state.data?.items.some((item) =>
        ['pending', 'running'].includes(item.moderation_status),
      )
        ? 5000
        : false,
  });

  // Optional Year-Month quick scrubber when user opens timeline buckets
  const [scrubberOpen, setScrubberOpen] = useState(false);
  const tzOffsetMinutes = -new Date().getTimezoneOffset();
  const bucketParams = new URLSearchParams(queryParams);
  bucketParams.delete('page');
  bucketParams.delete('sort');
  bucketParams.delete('date_from');
  bucketParams.delete('date_to');
  bucketParams.set('tz_offset_minutes', String(tzOffsetMinutes));
  const bucketQueryString = bucketParams.toString();
  const buckets = useQuery({
    queryKey: ['images-timeline', ownerId, bucketQueryString],
    queryFn: () =>
      api<{ days: TimelineDayBucket[] }>(
        `/images/timeline-buckets?${bucketQueryString}`,
      ),
    enabled: scrubberOpen,
  });

  const deepLinkItem = useQuery({
    queryKey: ['images', 'lightbox-target', ownerId, lightboxParam],
    queryFn: async () => {
      const res = await api<Page<Picture>>(`/images?ids=${encodeURIComponent(lightboxParam)}`);
      return res.items[0] || null;
    },
    enabled: !!lightboxParam,
  });

  useEffect(() => {
    if (lightboxParam) {
      setLightboxId(lightboxParam);
    }
  }, [lightboxParam]);

  const items = images.data?.items ?? EMPTY_PICTURES;
  const totalCount = images.data?.total;
  const currentAlbum = albums.data?.find((a) => a.id === albumParam);
  const missingAlbum =
    invalidAlbum ||
    (albumParam !== 'all' &&
      albums.isSuccess &&
      !albums.data.some((a) => a.id === albumParam));

  const invalidUploadAlbum =
    uploadAlbum !== 'all' &&
    (!/^[0-9a-f-]{36}$/.test(uploadAlbum) ||
      (albums.isSuccess && !albums.data.some((a) => a.id === uploadAlbum)));

  const selectable = items.filter(
    (item) => !picking || (!item.deleted_at && !pictureInAlbum(item, albumParam)),
  );
  const chosen = items.filter((item) => selected.includes(item.id));
  const committedQueue = queue.filter((item) => item.status !== '暂缓');
  const unfinishedUploads = committedQueue.filter(
    (item) => !item.image && item.file,
  ).length;

  const timelineGroups = useMemo(() => {
    const groups: Array<{
      dayKey: string;
      heading: string;
      items: Picture[];
    }> = [];
    const map = new Map<string, (typeof groups)[number]>();
    items.forEach((item) => {
      const key = toLocalDayKey(item.taken_at || item.created_at);
      let grp = map.get(key);
      if (!grp) {
        grp = { dayKey: key, heading: formatDayHeading(key), items: [] };
        map.set(key, grp);
        groups.push(grp);
      }
      grp.items.push(item);
    });
    return groups;
  }, [items]);
  const visualItems = useMemo(() => {
    const base = viewMode === 'timeline' ? timelineGroups.flatMap((group) => group.items) : items;
    if (deepLinkItem.data && !base.some((i) => i.id === deepLinkItem.data!.id)) {
      return [deepLinkItem.data, ...base];
    }
    return base;
  }, [viewMode, timelineGroups, items, deepLinkItem.data]);
  const visualIndex = useMemo(() => new Map(visualItems.map((item, i) => [item.id, i])), [visualItems]);

  useEffect(() => {
    if (
      !images.isPending &&
      !images.isFetching &&
      !images.isError &&
      page > 1 &&
      items.length === 0
    ) {
      changeFilters({ page: String(page - 1) }, true);
      setSelected([]);
      lastClickedIdx.current = null;
    }
  }, [images.isPending, images.isFetching, images.isError, items.length, page, changeFilters]);

  function handleFilesUpload(files: FileList | File[]) {
    if (busyAction) {
      toast.info('当前操作处理中，请稍候');
      return;
    }
    if (invalidUploadAlbum) {
      toast.error('目标相册不存在，请重新选择上传相册');
      return;
    }
    if (uploadAlbum !== 'all' && (!albums.isSuccess || albums.isFetching)) {
      toast.error('正在读取相册信息，请稍候');
      return;
    }
    upload(files, uploadAlbum, uploadPrivate, uploadStripMeta);
  }

  const uploadHandlerRef = useRef(handleFilesUpload);
  uploadHandlerRef.current = handleFilesUpload;

  useEffect(() => {
    if (picking) return;
    const onPaste = (event: ClipboardEvent) => {
      const target = event.target;
      if (
        target instanceof Element &&
        target.closest(
          'input, textarea, [contenteditable="true"], [role="dialog"], [role="alertdialog"]',
        )
      )
        return;
      if (
        document.querySelector('[role="dialog"], [role="alertdialog"]') ||
        !event.clipboardData?.files.length
      )
        return;
      event.preventDefault();
      uploadHandlerRef.current(event.clipboardData.files);
    };
    document.addEventListener('paste', onPaste);
    return () => document.removeEventListener('paste', onPaste);
  }, [picking]);

  async function fetchFullDayPictures(
    dayKey: string,
    fallback: Picture[],
  ): Promise<Picture[]> {
    const range = dayKeyToUtcRange(dayKey);
    if (!range || (!images.data?.has_more && page === 1)) {
      return fallback;
    }
    setLoadingDayKey(dayKey);
    try {
      const collected: Picture[] = [];
      for (let p = 1; p <= 20; p++) {
        const qp = new URLSearchParams(queryParams);
        qp.set('page', String(p));
        qp.set('sort', 'timeline');
        qp.set('date_from', range.from);
        qp.set('date_to', range.to);
        const res = await api<Page<Picture>>(`/images?${qp.toString()}`);
        collected.push(...res.items);
        if (!res.has_more) break;
      }
      return collected.length > 0 ? collected : fallback;
    } catch (error) {
      toast.error(errorMessage(error, '无法读取当日图片'));
      return [];
    } finally {
      setLoadingDayKey(null);
    }
  }

  async function handleDirectCopy(picture: Picture) {
    try {
      const [latest] = await latestPictures([picture]);
      updateImages([latest]);
      if (
        sharingProblem(latest) ||
        !(await copyTextToClipboard(latest.url, '直链已复制'))
      ) {
        setCopying([latest]);
      }
    } catch {
      setCopying([picture]);
    }
  }

  async function handleToggleSingleVisibility(picture: Picture) {
    setBusyAction(true);
    try {
      const nextPublic = !picture.is_public;
      await api(`/images/${picture.id}/visibility`, 'PATCH', {
        is_public: nextPublic,
      });
      updateImages([{ ...picture, is_public: nextPublic }]);
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['admin-overview'] }),
      ]);
      toast.success(nextPublic ? '已设为公开' : '已设为私有');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleBatchVisibility(nextPublic: boolean) {
    if (!chosen.length || busyAction) return;
    const targets = chosen.filter(
      (item) => !item.deleted_at && item.is_public !== nextPublic,
    );
    if (!targets.length) {
      setSelected([]);
      return;
    }
    setBusyAction(true);
    let updatedCount = 0;
    try {
      if (targets.length > 1) {
        const res = await api<BatchImageResult>('/images/batch', 'POST', {
          ids: targets.map((item) => item.id),
          action: 'visibility',
          is_public: nextPublic,
        });
        updatedCount = res.processed;
      } else {
        await api(`/images/${targets[0].id}/visibility`, 'PATCH', {
          is_public: nextPublic,
        });
        updatedCount = 1;
      }
      updateImages(targets.map((item) => ({ ...item, is_public: nextPublic })));
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['admin-overview'] }),
      ]);
      setSelected([]);
      toast.success(
        nextPublic
          ? `已将 ${updatedCount} 张图片设为公开`
          : `已将 ${updatedCount} 张图片设为私有`,
      );
    } catch (error) {
      await client.invalidateQueries({ queryKey: ['images'] });
      toast.error(errorMessage(error));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleMovePictures(
    pictures: Picture[],
    destination: string,
    additive = false,
  ) {
    if (!pictures.length || busyAction) return;
    setBusyAction(true);
    let moved = 0;
    try {
      const targetAlbum = destination === 'none' ? null : destination;
      if (additive && targetAlbum) {
        const res = await api<BatchImageResult>('/images/batch', 'POST', {
          ids: pictures.map((item) => item.id),
          action: 'add_album',
          album_id: targetAlbum,
        });
        moved = res.processed;
        updateImages(
          pictures.map((item) => {
            const nextIds = Array.from(
              new Set([
                ...(item.album_ids ?? (item.album_id ? [item.album_id] : [])),
                targetAlbum,
              ]),
            );
            return {
              ...item,
              album_ids: nextIds,
              album_id: nextIds[0] ?? null,
            };
          }),
        );
        setSelected([]);
      } else if (destination === 'none' && albumParam !== 'all') {
        const res = await api<BatchImageResult>('/images/batch', 'POST', {
          ids: pictures.map((item) => item.id),
          action: 'remove_album',
          album_id: albumParam,
        });
        moved = res.processed;
        updateImages(
          pictures.map((item) => {
            const nextIds = (
              item.album_ids ?? (item.album_id ? [item.album_id] : [])
            ).filter((id) => id !== albumParam);
            return {
              ...item,
              album_ids: nextIds,
              album_id: nextIds[0] ?? null,
            };
          }),
        );
        setSelected([]);
      } else if (pictures.length >= 3) {
        const res = await api<BatchImageResult>('/images/batch', 'POST', {
          ids: pictures.map((item) => item.id),
          action: 'move',
          album_id: targetAlbum,
        });
        moved = res.processed;
        updateImages(
          pictures.map((item) => ({
            ...item,
            album_id: targetAlbum,
            album_ids: targetAlbum ? [targetAlbum] : [],
          })),
        );
        setSelected([]);
      } else {
        for (const item of pictures) {
          await api(`/images/${item.id}`, 'PATCH', {
            album_id: targetAlbum,
          });
          updateImages([
            {
              ...item,
              album_id: targetAlbum,
              album_ids: targetAlbum ? [targetAlbum] : [],
            },
          ]);
          moved++;
          setSelected((ids) => ids.filter((id) => id !== item.id));
        }
      }
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['albums'] }),
      ]);
      toast.success(
        destination === 'none'
          ? `已将 ${moved} 张图片移出相册`
          : additive
            ? `已将 ${moved} 张图片同时加入相册`
            : `已移动 ${moved} 张图片`,
      );
      setMovingOpen(false);
      setKeepExistingAlbums(false);
      if (picking) {
        setPicking(false);
        changeFilters({});
      }
    } catch (error) {
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['albums'] }),
      ]);
      toast.error(
        `已完成 ${moved} 张，剩余 ${pictures.length - moved} 张未完成：${errorMessage(error)}`,
      );
    } finally {
      setBusyAction(false);
    }
  }

  async function handleBatchScene(nextScene: PictureScene) {
    if (!chosen.length || busyAction) return;
    setBusyAction(true);
    try {
      const res = await api<BatchImageResult>('/images/batch', 'POST', {
        ids: chosen.map((item) => item.id),
        action: 'scene',
        scene: nextScene,
      });
      updateImages(chosen.map((item) => ({ ...item, scene: nextScene })));
      await client.invalidateQueries({ queryKey: ['images'] });
      setSelected([]);
      toast.success(`已将 ${res.processed} 张图片切换为「${SCENE_LABELS[nextScene]}」`);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleDownloadZip(ids?: string[], album?: Album) {
    if (zipping) return;
    setZipping(true);
    try {
      if (album) {
        await downloadZipArchive(
          `/albums/${album.id}/download-zip`,
          'GET',
          undefined,
          `${album.name || 'album'}.zip`,
        );
        toast.success(`相册「${album.name}」打包下载已开始`);
      } else if (ids && ids.length > 0) {
        await downloadZipArchive(
          '/images/download-zip',
          'POST',
          { ids },
          `piccove-${ids.length}-images.zip`,
        );
        toast.success(`已发起 ${ids.length} 张图片打包下载`);
      }
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setZipping(false);
    }
  }

  async function handleConfirmDelete() {
    if (!deleting.length || busyAction) return;
    setBusyAction(true);
    try {
      const removed = await trashPictures(deleting, client, removeImage);
      if (inspecting && removed.includes(inspecting.id)) setInspecting(null);
      setSelected((ids) => ids.filter((id) => !removed.includes(id)));
      setDeleting([]);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusyAction(false);
    }
  }

  async function favoritePictures(pictures: Picture[], value: boolean, batch = false) {
    setBusyAction(true);
    try {
      await setPictureFavorite(client, pictures, value, batch);
      if (batch) setSelected([]);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusyAction(false);
    }
  }

  function toggleSelectCard(id: string, idx: number, shiftKey: boolean) {
    if (shiftKey && lastClickedIdx.current !== null) {
      const start = Math.min(lastClickedIdx.current, idx);
      const end = Math.max(lastClickedIdx.current, idx);
      const rangeIds = visualItems
        .slice(start, end + 1)
        .filter((item) => selectable.some((s) => s.id === item.id))
        .map((item) => item.id);
      setSelected((prev) => Array.from(new Set([...prev, ...rangeIds])));
    } else {
      setSelected((prev) =>
        prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
      );
      lastClickedIdx.current = idx;
    }
  }

  const totalPages =
    totalCount !== undefined ? Math.max(1, Math.ceil(totalCount / 48)) : null;

  const pageTitle = picking
    ? `移入「${currentAlbum?.name || '相册'}」`
    : currentAlbum
      ? currentAlbum.name
      : aiCategoryParam
        ? `智能分类 · ${AI_CATEGORY_LABELS[aiCategoryParam] || aiCategoryParam}`
        : locationParam
          ? `拍摄地点 · ${locationParam}`
          : dateParam
            ? `日期归档 · ${dateParam}`
            : '';
  const filterTitle = [
    pageTitle,
    personIdParam && `人物 · ${personName}`,
    placePathParam && `拍摄地点 · ${placePathParam.split('/').join(' / ')}`,
  ].filter(Boolean).join(' ｜ ');

  const defaultSceneTitle =
    sceneParam === 'hosting'
      ? '图床外链库'
      : sceneParam === 'album'
        ? '家庭相册库'
        : '我的图片库';

  function renderPictureCard(item: Picture, idx: number) {
    const aiPath = canUseAiReference(item, ownerId) ? `/app/ai?ref=${item.id}` : null;
    const isSelected = selected.includes(item.id);
    const inTargetAlbum = pictureInAlbum(item, albumParam);
    const isDisabledPick =
      picking && (!!item.deleted_at || inTargetAlbum);
    const restrictedPreview =
      !!item.deleted_at ||
      (['blocked', 'review'].includes(item.moderation_status) &&
        !me.data?.user.is_admin);
    const showReviewBadge =
      item.moderation_status &&
      !['unreviewed', 'passed', 'exempt'].includes(item.moderation_status);

    return (
      <ContextMenu key={item.id}>
        <ContextMenuTrigger asChild>
          <Card
            className={cn(
              'group overflow-hidden transition-all',
              isSelected
                ? 'ring-2 ring-primary border-primary'
                : 'hover:border-primary/40',
            )}
          >
            {/* Preview Area */}
            <div className="relative aspect-[4/3] bg-muted/60 overflow-hidden">
              <button
                type="button"
                onClick={() => {
                  if (picking && !isDisabledPick) {
                    toggleSelectCard(item.id, idx, false);
                  } else {
                    setLightboxId(item.id);
                  }
                }}
                className="cursor-pointer w-full h-full flex items-center justify-center focus-visible:outline-hidden"
              >
                {restrictedPreview ? (
                  <span className="text-xs text-muted-foreground px-3 text-center">
                    {item.deleted_at
                      ? '待清理'
                      : item.moderation_reason || '受审核限制'}
                  </span>
                ) : (
                  <img
                    src={item.thumbnail_url || item.url}
                    alt={item.original_name}
                    loading="lazy"
                    className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                  />
                )}
              </button>

              {item.media_kind === 'video' && <span className="pointer-events-none absolute bottom-2 end-2 rounded bg-black/70 px-2 py-0.5 text-xs font-semibold tabular-nums text-white">▶ {formatDuration(item.duration_ms ?? undefined) || '视频'}</span>}
              {/* Top-Left Selection Checkbox (44x44px hit target) */}
              <div
                className={cn(
                  'absolute start-0.5 top-0.5 z-10 transition-opacity',
                  isSelected
                    ? 'opacity-100'
                    : 'opacity-100 sm:opacity-0 sm:group-hover:opacity-100 focus-within:opacity-100',
                )}
              >
                <button
                  type="button"
                  role="checkbox"
                  aria-checked={isSelected}
                  aria-label={`选择 ${item.original_name}`}
                  disabled={busyAction || isDisabledPick}
                  onClick={(e) => {
                    e.stopPropagation();
                    toggleSelectCard(item.id, idx, e.shiftKey);
                  }}
                  className={cn(
                    'cursor-pointer flex size-11 items-center justify-center focus-visible:outline-hidden',
                    isDisabledPick && 'opacity-40 pointer-events-none',
                  )}
                >
                  <span
                    className={cn(
                      'flex size-6 items-center justify-center rounded-md border shadow-xs transition-colors',
                      isSelected
                        ? 'bg-primary border-primary text-primary-foreground'
                        : 'bg-background/90 backdrop-blur-xs border-border hover:border-primary',
                    )}
                  >
                    {isSelected && (
                      <svg
                        viewBox="0 0 14 14"
                        className="size-3.5 fill-none stroke-current stroke-[2.2]"
                      >
                        <path d="M2.5 7.5L5.5 10.5L11.5 3.5" />
                      </svg>
                    )}
                  </span>
                </button>
              </div>

              {/* Top-Right Status Badges */}
              <div className="absolute end-2 top-2 flex flex-col items-end gap-1 pointer-events-none">
                {(item.active_shares ?? 0) > 0 && (
                  <button type="button" onClick={() => { setInspectShares(true); setInspecting(item); }}
                    className="pointer-events-auto cursor-pointer rounded-md bg-background/95 px-2 py-0.5 text-[11px] font-semibold text-primary shadow-sm">
                    分享中
                  </button>
                )}
                {!item.is_public && (
                  <Badge
                    size="xs"
                    variant="secondary"
                    className="bg-zinc-900/75 text-white border-0 backdrop-blur-xs"
                  >
                    <Lock className="size-2.5" />
                    私有
                  </Badge>
                )}
                {showReviewBadge && (
                  <Badge
                    size="xs"
                    variant={reviewBadgeVariant(item.moderation_status)}
                  >
                    {REVIEW_LABELS[item.moderation_status] ||
                      item.moderation_status}
                  </Badge>
                )}
                {picking && inTargetAlbum && (
                  <Badge size="xs" variant="info">
                    已在相册
                  </Badge>
                )}
              </div>
            </div>

            {/* Footer */}
            <CardContent
              className={cn(
                'flex items-center justify-between gap-1.5',
                viewMode === 'compact' ? 'p-2.5' : 'px-3.5 py-2.5',
              )}
            >
              <button
                type="button"
                onClick={() => setInspecting(item)}
                className="cursor-pointer min-w-0 flex-1 text-start focus-visible:outline-hidden"
              >
                <p
                  className="text-xs font-medium text-mono truncate hover:text-primary transition-colors"
                  title={item.original_name}
                >
                  {item.original_name}
                </p>
                {viewMode !== 'compact' && (
                  <p className="text-[11px] text-muted-foreground tabular-nums mt-0.5 truncate">
                    {item.width} × {item.height} · {size(item.size_bytes)}
                    {item.location_name ? ` · ${item.location_name}` : ''}
                  </p>
                )}
              </button>

              <div className="flex items-center gap-0.5 shrink-0">
                <Button size="sm" mode="icon" variant="ghost" disabled={busyAction || !!item.deleted_at}
                  aria-pressed={!!item.is_favorite} aria-label={`${item.is_favorite ? '取消收藏' : '收藏'} ${item.original_name}`}
                  className={cn('size-7 sm:opacity-0 sm:group-hover:opacity-100 focus-visible:opacity-100', item.is_favorite && 'text-amber-600 sm:opacity-100')}
                  onClick={() => void favoritePictures([item], !item.is_favorite)}>
                  <Star className={cn('size-3.5', item.is_favorite && 'fill-current')} />
                </Button>
                <Button
                  size="sm"
                  mode="icon"
                  variant="ghost"
                  disabled={!!item.deleted_at}
                  onClick={() => void handleDirectCopy(item)}
                  aria-label={`复制 ${item.original_name} 链接`}
                  title="复制直链"
                  className="size-7.5"
                >
                  <Copy className="size-3.5" />
                </Button>

                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Button
                      size="sm"
                      mode="icon"
                      variant="ghost"
                      aria-label={`更多操作 ${item.original_name}`}
                      className="size-7.5"
                    >
                      <MoreHorizontal className="size-3.5" />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end" className="w-44">
                    <DropdownMenuItem onSelect={() => setInspecting(item)}>
                      <Info />
                      详情与私密分享
                    </DropdownMenuItem>
                    {aiPath && (
                      <DropdownMenuItem asChild>
                        <Link to={aiPath}><Sparkles />AI 微调</Link>
                      </DropdownMenuItem>
                    )}
                    <DropdownMenuItem onSelect={() => setCopying([item])}>
                      <Copy />
                      选择外链格式
                    </DropdownMenuItem>
                    <DropdownMenuItem
                      disabled={!!sharingProblem(item)}
                      onSelect={() => setQrPicture(item)}
                    >
                      <QrCode />
                      二维码分享
                    </DropdownMenuItem>
                    {!item.deleted_at && (
                      <DropdownMenuItem
                        disabled={
                          busyAction ||
                          (!item.is_public &&
                            ['blocked', 'review'].includes(
                              item.moderation_status,
                            ))
                        }
                        onSelect={() => void handleToggleSingleVisibility(item)}
                      >
                        {item.is_public ? <Lock /> : <Globe />}
                        {item.is_public ? '设为私有' : '设为公开'}
                      </DropdownMenuItem>
                    )}
                    {(item.album_id || (item.album_ids?.length ?? 0) > 0) && !item.deleted_at && (
                      <DropdownMenuItem
                        disabled={busyAction}
                        onSelect={() => void handleMovePictures([item], 'none')}
                      >
                        <FolderOutput />
                        移出相册
                      </DropdownMenuItem>
                    )}
                    {currentAlbum && !item.deleted_at && currentAlbum.cover_id !== item.id && (
                      <DropdownMenuItem
                        disabled={busyAction}
                        onSelect={() => {
                          void api(`/albums/${currentAlbum.id}`, 'PATCH', {
                            name: currentAlbum.name,
                            description: currentAlbum.description,
                            cover_image_id: item.id,
                          })
                            .then(async () => {
                              await client.invalidateQueries({ queryKey: ['albums'] });
                              toast.success(`已设为「${currentAlbum.name}」相册封面`);
                            })
                            .catch((err) => toast.error(errorMessage(err)));
                        }}
                      >
                        <Images />
                        设为本相册封面
                      </DropdownMenuItem>
                    )}
                    <DropdownMenuSeparator />
                    <DropdownMenuItem
                      variant="destructive"
                      disabled={busyAction}
                      onSelect={() => setDeleting([item])}
                    >
                      <Trash2 />
                      移入回收站
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            </CardContent>
          </Card>
        </ContextMenuTrigger>

        <ContextMenuContent className="w-48">
          <ContextMenuItem onSelect={() => setLightboxId(item.id)}>
            大图预览
          </ContextMenuItem>
          <ContextMenuItem onSelect={() => setInspecting(item)}>
            详情与私密分享
          </ContextMenuItem>
          {aiPath && (
            <ContextMenuItem asChild>
              <Link to={aiPath}><Sparkles />AI 微调</Link>
            </ContextMenuItem>
          )}
          <ContextMenuSeparator />
          <ContextMenuItem
            disabled={!!sharingProblem(item)}
            onSelect={() => void copyTextToClipboard(item.url, '直链已复制')}
          >
            复制 URL 直链
          </ContextMenuItem>
          <ContextMenuItem
            disabled={!!sharingProblem(item)}
            onSelect={() =>
              void copyTextToClipboard(
                imageLink(item, 'markdown'),
                'Markdown 已复制',
              )
            }
          >
            复制 Markdown
          </ContextMenuItem>
          <ContextMenuItem onSelect={() => setCopying([item])}>
            更多链接格式…
          </ContextMenuItem>
          <ContextMenuItem
            onSelect={() => void handleDownloadZip([item.id])}
          >
            下载压缩包 (ZIP)
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem
            variant="destructive"
            onSelect={() => setDeleting([item])}
          >
            移入回收站
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    );
  }

  return (
    <div className="container space-y-5 pb-20"
      onDragOver={(e) => { if (!picking && e.dataTransfer.types.includes('Files')) { e.preventDefault(); setDragging(true); } }}
      onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false); }}
      onDrop={(e) => {
        if (picking || !e.dataTransfer.types.includes('Files')) return;
        e.preventDefault();
        setDragging(false);
        handleFilesUpload(e.dataTransfer.files);
      }}>

      {/* Page Header */}
      <Toolbar>
        <ToolbarHeading
          title={filterTitle || defaultSceneTitle}
          description={
            picking
              ? '勾选需要归入此相册的图片'
              : currentAlbum
                ? albumBreadcrumbs.length > 1
                  ? `目录：${albumBreadcrumbs.map((a) => a.name).join(' / ')}`
                  : currentAlbum.description || '管理此相册中的图片素材'
                : sceneParam === 'hosting'
                  ? '聚焦外链分发与论坛 Markdown / BBCode 素材，支持与家庭相册自由双向流转'
                  : '按时间轴或分类浏览图库；多图排序与批量取论坛链接推荐使用独立「上传图片」工作台'
          }
          badge={
            totalCount !== undefined ? (
              <Badge variant="secondary" appearance="light" size="sm">
                {totalCount} 张
              </Badge>
            ) : undefined
          }
        />
        <ToolbarActions>
          <Button variant="outline" size="sm" onClick={() => setMySharesOpen(true)}><Share2 />我的分享</Button>
          {currentAlbum && (
            <>
              <Button
                variant="outline"
                size="sm"
                disabled={zipping || items.length === 0}
                onClick={() => void handleDownloadZip(undefined, currentAlbum)}
              >
                <Download />
                {zipping ? '打包中…' : '打包下载相册'}
              </Button>
              <Button variant="outline" size="sm" onClick={() => setAlbumShareOpen(true)}>
                私密分享相册
              </Button>
            </>
          )}
          {archiveFilters.map(([key, label]) => (
            <Button key={key} variant="outline" size="sm" onClick={() => changeFilters({ [key]: '' })}>
              <X />
              {archiveFilters.length === 1 ? '清除归档筛选' : `清除${label}筛选`}
            </Button>
          ))}

          {albumParam !== 'all' && (
            <>
              <Button variant="outline" size="sm" asChild>
                <Link
                  to={
                    currentAlbum?.parent_id
                      ? `/app/albums?parent=${currentAlbum.parent_id}`
                      : '/app/albums'
                  }
                >
                  <ArrowLeft />
                  返回相册
                </Link>
              </Button>
              {picking ? (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    setPicking(false);
                    changeFilters({});
                    setSelected([]);
                  }}
                >
                  取消移入
                </Button>
              ) : (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={!currentAlbum}
                  onClick={() => {
                    setPicking(true);
                    changeFilters({});
                    setSelected([]);
                  }}
                >
                  <FolderInput />
                  从图库移入
                </Button>
              )}
            </>
          )}

          {committedQueue.length > 0 && (
            <Button
              variant="outline"
              size="sm"
              onClick={() => setUploadSheetOpen(true)}
            >
              上传记录（{committedQueue.length}）
            </Button>
          )}
        </ToolbarActions>
      </Toolbar>

      {/* Unfinished Restored Queue Banner */}
      {storageError && (
        <div
          role="alert"
          className="rounded-xl border border-amber-500/30 bg-amber-500/10 px-4 py-2.5 text-xs text-amber-700 dark:text-amber-400"
        >
          {storageError}
        </div>
      )}
      {!uploading && unfinishedUploads > 0 && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-primary/25 bg-primary/5 px-4 py-2.5 text-sm"
        >
          <span className="text-foreground">
            检测到 <strong>{unfinishedUploads}</strong> 张上次未完成的待传图片
          </span>
          <Button
            size="sm"
            variant="primary"
            onClick={() => setUploadSheetOpen(true)}
          >
            查看并继续上传
          </Button>
        </div>
      )}

      {/* Quick Inline Dropzone */}
      {!picking && (
        <div
          aria-busy={uploading}
          aria-label="图片上传区域，支持拖放或直接粘贴"
          className={cn('flex flex-wrap items-center gap-2 rounded-xl border bg-card px-3 py-2', dragging && 'border-primary bg-primary/5 ring-2 ring-primary/20')}>
              <span className="me-auto flex items-center gap-2 text-xs font-medium"><CloudUpload className="size-4 text-primary" />拖放或粘贴上传</span>
              <Select
                value={uploadAlbum}
                disabled={busyAction}
                onValueChange={setUploadAlbum}
              >
                <SelectTrigger
                  aria-label="上传到相册"
                  size="sm"
                  className="w-[155px]"
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">不放入相册</SelectItem>
                  {invalidUploadAlbum && (
                    <SelectItem value={uploadAlbum} disabled>
                      失效相册
                    </SelectItem>
                  )}
                  {albumOptions.map(({ album, pathLabel }) => (
                    <SelectItem key={album.id} value={album.id}>
                      {pathLabel}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>

              <div
                role="group"
                aria-label="上传可见性"
                className="inline-flex h-7 items-center rounded-md border border-input bg-muted/60 p-0.5 text-xs"
              >
                <button
                  type="button"
                  onClick={() => setUploadPrivate(false)}
                  className={cn(
                    'cursor-pointer inline-flex items-center gap-1 rounded-xs px-2 py-1 font-medium transition-colors',
                    !uploadPrivate
                      ? 'bg-background text-mono shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <Globe className="size-3" />
                  公开
                </button>
                <button
                  type="button"
                  onClick={() => setUploadPrivate(true)}
                  className={cn(
                    'cursor-pointer inline-flex items-center gap-1 rounded-xs px-2 py-1 font-medium transition-colors',
                    uploadPrivate
                      ? 'bg-background text-mono shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <Lock className="size-3" />
                  私有
                </button>
              </div>

              <button
                type="button"
                aria-pressed={uploadStripMeta}
                disabled={busyAction}
                onClick={() => setUploadStripMeta((v) => !v)}
                title="上传时自动清除 JPEG/PNG/WebP 的 EXIF 拍摄信息与 GPS 定位元数据"
                className={cn(
                  'cursor-pointer inline-flex h-7 items-center gap-1 rounded-md border px-2.5 text-xs font-medium transition-colors',
                  uploadStripMeta
                    ? 'border-primary bg-primary/10 text-primary'
                    : 'border-input bg-muted/40 text-muted-foreground hover:text-foreground',
                )}
              >
                <Eraser className="size-3" />
                去隐私信息
              </button>

              <Button
                size="sm"
                variant="outline"
                disabled={busyAction || !uploadsReady}
                onClick={() => fileInputRef.current?.click()}
              >
                <CloudUpload />
                {limits.videoEnabled
                  ? (uploading ? '追加文件' : '选择图片或视频')
                  : (uploading ? '追加图片' : '选择图片')}
              </Button>
              <input
                ref={fileInputRef}
                hidden
                type="file"
                multiple
                accept={mediaAccept(limits.videoEnabled)}
                onChange={(e) => {
                  if (e.target.files) {
                    handleFilesUpload(e.target.files);
                    e.currentTarget.value = '';
                  }
                }}
              />

              <Button size="sm" variant="ghost" asChild><Link to="/app/upload">上传工作台（预览排序）</Link></Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busyAction || !uploadsReady}
                onClick={() => folderInputRef.current?.click()}
              >
                选择文件夹
              </Button>
              <input
                ref={folderInputRef}
                hidden
                type="file"
                multiple
                {...{ webkitdirectory: '' }}
                onChange={(e) => {
                  if (e.target.files) {
                    handleFilesUpload(
                      Array.from(e.target.files).filter(isMediaFile),
                    );
                    e.currentTarget.value = '';
                  }
                }}
              />
        </div>
      )}

      {/* Filter & View Switcher Bar */}
      <Card>
        <CardContent className="p-3 sm:px-4 space-y-3">
          {!picking && (
            <div className="flex flex-wrap items-center justify-between gap-2 pb-2 border-b border-border/70">
              <div
                role="group"
                aria-label="筛选空间"
                className="inline-flex items-center rounded-lg border border-border bg-muted/40 p-0.5 text-xs"
              >
                {([
                  ['all', '全部空间'],
                  ['album', '家庭相册'],
                  ['hosting', '图床外链'],
                ] as const).map(([val, label]) => (
                  <button
                    key={val}
                    type="button"
                    onClick={() => changeFilters({ scene: val })}
                    className={cn(
                      'cursor-pointer rounded-md px-2.5 py-1 font-medium transition-colors',
                      sceneParam === val
                        ? 'bg-background text-mono shadow-2xs'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                  >
                    {label}
                  </button>
                ))}
              </div>

              <div
                role="group"
                aria-label="筛选媒体类型"
                className="inline-flex items-center rounded-lg border border-border bg-muted/40 p-0.5 text-xs"
              >
                {([
                  ['all', '全部媒体', null],
                  ['image', '图片', Images],
                  ['video', '视频', Film],
                ] as const).map(([val, label, Icon]) => (
                  <button
                    key={val}
                    type="button"
                    onClick={() => changeFilters({ media_kind: val })}
                    className={cn(
                      'cursor-pointer inline-flex items-center gap-1 rounded-md px-2.5 py-1 font-medium transition-colors',
                      mediaKindParam === val
                        ? 'bg-background text-mono shadow-2xs'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                  >
                    {Icon && <Icon className="size-3" />}
                    {label}
                  </button>
                ))}
              </div>
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-2.5 flex-1 min-w-[220px]">
              <label className="inline-flex items-center gap-2 text-xs font-medium text-secondary-foreground cursor-pointer select-none pe-1">
                <Checkbox
                  size="sm"
                  disabled={busyAction || selectable.length === 0}
                  checked={
                    selectable.length > 0 && chosen.length === selectable.length
                  }
                  onCheckedChange={(v) =>
                    setSelected(v === true ? selectable.map((i) => i.id) : [])
                  }
                  aria-label="选择本页"
                />
                全选本页
              </label>

              <div className="relative flex-1 max-w-[250px]">
                <Search className="size-3.5 text-muted-foreground absolute start-2.5 top-1/2 -translate-y-1/2" />
                <Input
                  variant="sm"
                  ref={searchRef}
                  value={searchInput}
                  maxLength={200}
                  onChange={(e) => changeSearch(e.target.value)}
                  placeholder="搜索名称或 AI 标签…"
                  aria-label="搜索图片名称"
                  className="ps-8 pe-7"
                />
                {searchInput && (
                  <button
                    type="button"
                    onClick={() => changeSearch('')}
                    aria-label="清空搜索"
                    className="cursor-pointer absolute end-2 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
                  >
                    <X className="size-3.5" />
                  </button>
                )}
              </div>

              {!picking && (
                <Select
                  value={albumParam}
                  onValueChange={(album) => changeFilters({ album })}
                >
                  <SelectTrigger
                    aria-label="筛选相册"
                    size="sm"
                    className="w-[155px]"
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="all">全部图片</SelectItem>
                    {albumOptions.map(({ album, pathLabel }) => (
                      <SelectItem key={album.id} value={album.id}>
                        {pathLabel}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              )}

              <Select
                value={visibilityFilter}
                onValueChange={(visibility) => changeFilters({ visibility })}
              >
                <SelectTrigger
                  aria-label="筛选可见性"
                  size="sm"
                  className="w-[110px]"
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">全部状态</SelectItem>
                  <SelectItem value="public">仅公开</SelectItem>
                  <SelectItem value="private">仅私有</SelectItem>
                </SelectContent>
              </Select>
              {me.data?.user.is_admin && <AdminStorageFilter value={storageId} onChange={id => changeFilters({ storage_id: id })} />}
              <Button size="sm" variant={favorite ? 'secondary' : 'outline'} aria-pressed={favorite} onClick={() => changeFilters({ favorite: String(!favorite) })}><Star />收藏</Button>
              <Select value={viewMode === 'timeline' ? 'timeline' : sort} onValueChange={(value) => changeFilters({ sort: value, ...(viewMode === 'timeline' && value !== 'timeline' ? { view: 'grid' } : {}) })}>
                <SelectTrigger size="sm" aria-label="图片排序" className="w-32"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="created">最新上传</SelectItem>
                  <SelectItem value="timeline">拍摄时间</SelectItem>
                  <SelectItem value="size">文件体积</SelectItem>
                </SelectContent>
              </Select>
            </div>

            <div className="flex items-center gap-2">
              <Button
                type="button"
                size="sm"
                variant={scrubberOpen ? 'secondary' : 'outline'}
                className="h-7 px-2.5 text-xs"
                onClick={() => setScrubberOpen((v) => !v)}
              >
                <CalendarDays className="size-3.5" />
                日期定位
              </Button>

              <div className="flex items-center gap-0.5 rounded-md border border-border p-0.5 bg-muted/40">
                <Button
                  size="sm"
                  variant={viewMode === 'timeline' ? 'secondary' : 'ghost'}
                  className="h-7 px-2 text-xs"
                  aria-label="时间轴视图"
                  onClick={() => changeFilters({ view: 'timeline' })}
                >
                  时间轴
                </Button>
                <Button
                  size="sm"
                  mode="icon"
                  variant={viewMode === 'grid' ? 'secondary' : 'ghost'}
                  className="size-7"
                  aria-label="舒适视图"
                  onClick={() => changeFilters({ view: 'grid' })}
                >
                  <Grid2x2 className="size-3.5" />
                </Button>
                <Button
                  size="sm"
                  mode="icon"
                  variant={viewMode === 'compact' ? 'secondary' : 'ghost'}
                  className="size-7"
                  aria-label="紧凑网格"
                  onClick={() => changeFilters({ view: 'compact' })}
                >
                  <Grid3x3 className="size-3.5" />
                </Button>
              </div>
            </div>
          </div>

          {/* Expandable Full Year-Month-Day Timeline Scrubber */}
          {scrubberOpen && (
            <TimelineDateScrubber
              days={buckets.data?.days ?? []}
              isPending={buckets.isPending}
              activeDate={dateParam}
              onSelectDate={(date) => changeFilters({ date })}
            />
          )}
        </CardContent>
      </Card>

      {missingAlbum && (
        <div
          role="alert"
          className="rounded-xl border border-destructive/30 bg-destructive/10 p-4 text-sm text-destructive flex items-center justify-between"
        >
          <span>所选相册不存在或无权访问</span>
          <Button
            size="sm"
            variant="outline"
            onClick={() => changeFilters({ album: 'all' })}
          >
            返回全部图片
          </Button>
        </div>
      )}

      {/* Gallery Content */}
      {invalidAlbum ? null : images.isPending ? (
        <div
          className={cn(
            'grid gap-4',
            viewMode === 'compact'
              ? 'grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-6'
              : 'grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5',
          )}
        >
          {Array.from({ length: 10 }).map((_, idx) => (
            <Card key={idx} className="overflow-hidden">
              <Skeleton className="aspect-[4/3] w-full rounded-none" />
              <CardContent className="p-3 space-y-2">
                <Skeleton className="h-4 w-3/4" />
                <Skeleton className="h-3 w-1/2" />
              </CardContent>
            </Card>
          ))}
        </div>
      ) : images.isError ? (
        <Card>
          <CardContent className="py-12 text-center space-y-3" role="alert">
            <p className="text-sm text-destructive">
              {errorMessage(images.error)}
            </p>
            <Button variant="outline" onClick={() => void images.refetch()}>
              重新加载
            </Button>
          </CardContent>
        </Card>
      ) : items.length === 0 ? (
        <Card>
          <CardContent className="py-16 flex flex-col items-center text-center gap-3">
            <span className="flex size-12 items-center justify-center rounded-2xl bg-muted text-muted-foreground">
              <Images className="size-6" />
            </span>
            <div className="space-y-1">
              <h2 className="text-base font-semibold text-mono">
                {hasFilters
                  ? '没有符合筛选条件的图片'
                  : albumParam !== 'all'
                    ? '此相册还没有图片'
                    : '图片库还是空的'}
              </h2>
              <p className="text-sm text-muted-foreground">
                {hasFilters
                  ? '试试调整关键词或重置筛选条件'
                  : albumParam !== 'all'
                    ? '可以直接上传图片，或从图库移入已有图片'
                    : '上传第一张图片，开启你的灵感图库'}
              </p>
            </div>
            <div className="flex items-center gap-2.5 mt-2">
              {hasFilters ? (
                <Button
                  variant="outline"
                  onClick={() => {
                    window.clearTimeout(searchTimer.current);
                    setSearchInput('');
                    changeFilters({ q: '', storage_id: 'all', scene: 'all', visibility: 'all', favorite: 'false', date: '', ai_category: '', location: '', person_id: '', person_name: '', place_path: '' });
                  }}
                >
                  重置筛选
                </Button>
              ) : (
                !picking && (
                  <>
                    <Button asChild>
                      <Link to="/app/upload">
                        <CloudUpload />
                        前往上传工作台
                      </Link>
                    </Button>
                    {currentAlbum && (
                      <Button
                        variant="outline"
                        onClick={() => {
                          setPicking(true);
                          changeFilters({});
                        }}
                      >
                        从图库移入
                      </Button>
                    )}
                  </>
                )
              )}
            </div>
          </CardContent>
        </Card>
      ) : viewMode === 'timeline' && !picking ? (
        <div className="space-y-6">
          {timelineGroups.map((group) => {
            const groupSelectableIds = group.items.map((item) => item.id);
            const allGroupSelected =
              groupSelectableIds.length > 0 &&
              groupSelectableIds.every((id) => selected.includes(id));

            return (
              <section key={group.dayKey} className="space-y-3">
                <div className="sticky top-[calc(var(--header-height)+6px)] z-10 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-border/80 bg-background/90 backdrop-blur-md px-3.5 py-2 shadow-2xs">
                  <div className="flex items-center gap-2.5 min-w-0">
                    <Checkbox
                      size="sm"
                      checked={allGroupSelected}
                      disabled={busyAction || groupSelectableIds.length === 0}
                      onCheckedChange={(checked) => {
                        if (checked === true) {
                          setSelected((prev) =>
                            Array.from(new Set([...prev, ...groupSelectableIds])),
                          );
                        } else {
                          setSelected((prev) =>
                            prev.filter((id) => !groupSelectableIds.includes(id)),
                          );
                        }
                      }}
                      aria-label={`选择 ${group.dayKey} 当日图片`}
                    />
                    <h3 className="text-sm font-semibold text-mono truncate">
                      {group.heading}
                    </h3>
                    <Badge size="xs" variant="secondary" appearance="light" className="shrink-0">
                      {group.items.length} 张
                    </Badge>
                  </div>

                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-7 px-2.5 text-xs shrink-0"
                    disabled={loadingDayKey === group.dayKey}
                    onClick={async () => {
                      const pics = await fetchFullDayPictures(
                        group.dayKey,
                        group.items,
                      );
                      setCopying(pics);
                    }}
                  >
                    <Copy className="size-3.5" />
                    {loadingDayKey === group.dayKey
                      ? '读取中…'
                      : '复制当日外链'}
                  </Button>
                </div>

                <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 gap-4">
                  {group.items.map((item) =>
                    renderPictureCard(item, visualIndex.get(item.id)!),
                  )}
                </div>
              </section>
            );
          })}
        </div>
      ) : (
        <div
          className={cn(
            'grid gap-4',
            viewMode === 'compact'
              ? 'grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-6'
              : 'grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5',
          )}
        >
          {visualItems.map(renderPictureCard)}
        </div>
      )}

      {/* Pagination */}
      {(page > 1 || !!images.data?.has_more) && (
        <div className="flex items-center justify-center gap-3 pt-2">
          <Button
            size="sm"
            variant="outline"
            disabled={busyAction || page === 1}
            onClick={() => {
              changeFilters({ page: String(page - 1) });
              setSelected([]);
              lastClickedIdx.current = null;
            }}
          >
            <ArrowLeft />
            上一页
          </Button>
          <span className="text-xs text-muted-foreground tabular-nums">
            第 {page} {totalPages ? `/ ${totalPages}` : ''} 页
          </span>
          <Button
            size="sm"
            variant="outline"
            disabled={busyAction || !images.data?.has_more}
            onClick={() => {
              changeFilters({ page: String(page + 1) });
              setSelected([]);
              lastClickedIdx.current = null;
            }}
          >
            下一页
            <ArrowRight />
          </Button>
        </div>
      )}

      {/* Floating Frosted Batch Action Island */}
      {chosen.length > 0 && (
        <div className="fixed bottom-5 start-1/2 -translate-x-1/2 z-40 max-w-[calc(100vw-24px)] rounded-2xl border border-border bg-card/95 backdrop-blur-md px-4 py-2.5 shadow-xl flex flex-wrap items-center gap-2">
          <Badge variant="primary" size="md" className="me-1">
            已选 {chosen.length} 张
          </Badge>

          {picking ? (
            <Button
              size="sm"
              disabled={busyAction || missingAlbum}
              onClick={() => void handleMovePictures(chosen, albumParam)}
            >
              <FolderInput />
              移入当前相册
            </Button>
          ) : (
            <>
              <Button
                size="sm"
                variant="outline"
                onClick={() => setCopying(chosen)}
              >
                <Copy />
                复制外链
              </Button>
              <Button
                size="sm"
                variant="outline"
                disabled={busyAction}
                onClick={() => setMovingOpen(true)}
              >
                <FolderInput />
                移动到相册
              </Button>
              <Button
                size="sm"
                variant="outline"
                disabled={busyAction || zipping}
                onClick={() => void handleDownloadZip(chosen.map((item) => item.id))}
              >
                <Download />
                {zipping ? '打包中…' : '打包下载'}
              </Button>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button size="sm" variant="outline" disabled={busyAction}>
                    <MoreHorizontal />
                    更多
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="center" className="w-48">
                  <DropdownMenuItem onSelect={() => void favoritePictures(chosen, true, true)}>
                    <Star />
                    收藏所选
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => void favoritePictures(chosen, false, true)}>
                    取消收藏所选
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onSelect={() => void handleBatchVisibility(true)}>
                    <Globe />
                    设为公开
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => void handleBatchVisibility(false)}>
                    <Lock />
                    设为私有
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onSelect={() => void handleBatchScene('album')}>
                    归入家庭相册
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => void handleBatchScene('hosting')}>
                    归入图床外链
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => void handleBatchScene('both')}>
                    相册 + 图床双栖
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onSelect={() => setBatchTakenAtOpen(true)}>
                    <Clock />
                    批量修改拍摄时间…
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => setBatchRenameOpen(true)}>
                    <FileEdit />
                    批量前缀重命名…
                  </DropdownMenuItem>
                  {albumParam !== 'all' && (
                    <>
                      <DropdownMenuSeparator />
                      <DropdownMenuItem onSelect={() => void handleMovePictures(chosen, 'none')}>
                        <FolderOutput />
                        移出当前相册
                      </DropdownMenuItem>
                    </>
                  )}
                </DropdownMenuContent>
              </DropdownMenu>
              <Button
                size="sm"
                variant="destructive"
                disabled={busyAction}
                onClick={() => setDeleting(chosen)}
              >
                <Trash2 />
                删除
              </Button>
            </>
          )}

          <Button
            size="sm"
            variant="ghost"
            disabled={busyAction}
            onClick={() => setSelected([])}
          >
            取消
          </Button>
        </div>
      )}

      <MySharesDialog open={mySharesOpen} onOpenChange={setMySharesOpen} />
      {albumShareOpen && currentAlbum && <AlbumShareDialog album={currentAlbum} onClose={() => setAlbumShareOpen(false)} />}
      <LightboxDialog
        items={visualItems}
        activeId={lightboxId}
        onSelectId={(id) => {
          setLightboxId(id);
          if (!id && lightboxParam) {
            changeFilters({ lightbox: '' }, true);
          }
        }}
        onInspect={(pic) => setInspecting(pic)}
        onOpenLinks={(pic) => setCopying([pic])}
        onUpdated={(updated) => {
          updateImages([updated]);
          if (inspecting?.id === updated.id) setInspecting(updated);
        }}
      />

      <BatchTakenAtDialog
        ids={chosen.map((i) => i.id)}
        open={batchTakenAtOpen}
        onClose={() => setBatchTakenAtOpen(false)}
        onDone={() => setSelected([])}
      />

      <BatchRenameDialog
        ids={chosen.map((i) => i.id)}
        open={batchRenameOpen}
        onClose={() => setBatchRenameOpen(false)}
        onDone={() => setSelected([])}
      />

      <ImageDetailSheet
        picture={inspecting}
        albums={albums.data}
        openShares={inspectShares}
        onClose={() => { setInspecting(null); setInspectShares(false); }}
        onUpdated={(updated) => {
          setInspecting(updated);
          updateImages([updated]);
        }}
        onOpenLightbox={(pic) => {
          setInspecting(null);
          setInspectShares(false);
          setLightboxId(pic.id);
        }}
        onOpenQr={(pic) => setQrPicture(pic)}
        onDelete={(pic) => setDeleting([pic])}
      />

      <LinksDialog pictures={copying} onClose={() => setCopying([])} />

      <ShareQrDialog image={qrPicture} onClose={() => setQrPicture(null)} />

      <Dialog
        open={movingOpen}
        onOpenChange={(open) => {
          if (!busyAction) setMovingOpen(open);
        }}
      >
        <DialogContent className="sm:max-w-[420px]">
          <DialogHeader>
            <DialogTitle>移动 {chosen.length} 张图片</DialogTitle>
            <DialogDescription>选择目标相册，或移出当前相册</DialogDescription>
          </DialogHeader>
          <Select
            value={moveTarget}
            onValueChange={(value) => {
              setMoveTarget(value);
              if (value === 'none') setKeepExistingAlbums(false);
            }}
            disabled={busyAction || !albums.isSuccess}
          >
            <SelectTrigger aria-label="目标相册">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="none">不放入相册（移出相册）</SelectItem>
              {albumOptions.map(({ album, pathLabel }) => (
                <SelectItem key={album.id} value={album.id}>
                  {pathLabel}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {moveTarget !== 'none' && (
            <label className="flex items-center gap-2 text-xs text-muted-foreground cursor-pointer select-none">
              <Checkbox
                size="sm"
                checked={keepExistingAlbums}
                onCheckedChange={(v) => setKeepExistingAlbums(v === true)}
                disabled={busyAction}
              />
              保留原相册归属（一图多相册共享，不占双份空间）
            </label>
          )}
          <DialogFooter className="flex-col sm:flex-row gap-2">
            <Button
              variant="outline"
              disabled={busyAction}
              onClick={() => {
                setMovingOpen(false);
                setCreatingAlbum(true);
              }}
              className="sm:me-auto"
            >
              <FolderPlus />
              新建相册并移入
            </Button>
            <Button
              variant="ghost"
              disabled={busyAction}
              onClick={() => setMovingOpen(false)}
            >
              取消
            </Button>
            <Button
              disabled={busyAction || !chosen.length || !albums.isSuccess}
              onClick={() =>
                void handleMovePictures(chosen, moveTarget, keepExistingAlbums)
              }
            >
              {busyAction
                ? '正在处理…'
                : moveTarget === 'none'
                  ? '移出相册'
                  : keepExistingAlbums
                    ? '同时加入相册'
                    : '确认移动'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <AlbumDialog
        open={creatingAlbum}
        allAlbums={albums.data || []}
        onClose={() => setCreatingAlbum(false)}
        onSaved={(created) => {
          setMoveTarget(created.id);
          void handleMovePictures(chosen, created.id, keepExistingAlbums);
        }}
      />

      <AlertDialog
        open={deleting.length > 0}
        onOpenChange={(open) => {
          if (!open && !busyAction) setDeleting([]);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              将 {deleting.length} 张图片移入回收站？
            </AlertDialogTitle>
            <AlertDialogDescription>
              移入回收站后外链与私密分享将立即停用；默认保留期内可随时前往「回收站」一键恢复或彻底删除释放配额。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busyAction}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={busyAction}
              onClick={(e) => {
                e.preventDefault();
                void handleConfirmDelete();
              }}
            >
              {busyAction ? '正在移入…' : '移入回收站'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
