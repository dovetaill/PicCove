import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Camera,
  ChevronsUpDown,
  Copy,
  Download,
  ExternalLink,
  Globe,
  Lock,
  MapPin,
  Maximize2,
  MoreHorizontal,
  QrCode,
  RotateCcw,
  RotateCw,
  Sparkles,
  Star,
  Trash2,
} from 'lucide-react';
import { Link } from 'react-router-dom';
import { toast } from 'sonner';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { ScrollArea } from '@/components/ui/scroll-area';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from '@/components/ui/sheet';
import { Switch } from '@/components/ui/switch';
import { FaceAvatar, PersonMergeDialog } from '@/features/albums/person-merge-dialog';
import { buildAlbumTreeOptions } from '@/lib/albums-tree';
import {
  AI_CATEGORY_LABELS,
  api,
  canUseAiReference, formatDuration,
  errorMessage,
  imageLink,
  LINK_FORMATS,
  REVIEW_LABELS,
  reviewBadgeVariant,
  SCENE_LABELS,
  sharingProblem,
  size,
  useMe,
  type Album,
  type ImageFaceAction,
  type ImageFaceItem,
  type Picture,
  type PictureScene,
} from '@/lib/api';
import { cn, formatDateTime } from '@/lib/utils';
import {
  copyTextToClipboard,
  invalidateImageQueries,
  setPictureFavorite,
} from '@/lib/image-actions';
import { SingleImageShareSection } from './share-config-popover';

function toLocalDateTimeInput(iso?: string | null): string {
  if (!iso) return '';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function initialAlbumIds(picture: Picture): string[] {
  if (picture.album_ids && picture.album_ids.length > 0) {
    return picture.album_ids;
  }
  return picture.album_id ? [picture.album_id] : [];
}

function sameIds(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((id, idx) => id === b[idx]);
}

function ImageFaces({ picture, onClose }: { picture: Picture; onClose: () => void }) {
  const client = useQueryClient();
  const [assigning, setAssigning] = useState<ImageFaceItem | null>(null);
  const faces = useQuery({
    queryKey: ['image-faces', picture.user_id, picture.id],
    queryFn: () => api<ImageFaceItem[]>(`/images/${picture.id}/faces`),
  });
  const edit = useMutation({
    mutationFn: ({ face, change }: { face: ImageFaceItem; change: ImageFaceAction }) =>
      api<void>(`/images/${picture.id}/faces/${face.id}`, 'PATCH', change),
    onError: (error) => toast.error(errorMessage(error)),
    onSuccess: async () => {
      setAssigning(null);
      toast.success('人脸归属已更新');
      await Promise.all([
        client.invalidateQueries({ queryKey: ['image-faces', picture.user_id, picture.id] }),
        client.invalidateQueries({ queryKey: ['smart-albums', picture.user_id] }),
        client.invalidateQueries({ queryKey: ['smart-people', picture.user_id] }),
        client.invalidateQueries({ queryKey: ['images'] }),
      ]);
    },
  });
  const setPersonCover = useMutation({
    mutationFn: ({ personId, faceId }: { personId: string; faceId: string }) =>
      api<void>(`/albums/smart/people/${personId}`, 'PATCH', { cover_face_id: faceId }),
    onError: (error) => toast.error(errorMessage(error)),
    onSuccess: async () => {
      toast.success('已设为该人物相册封面');
      await Promise.all([
        client.invalidateQueries({ queryKey: ['smart-people', picture.user_id] }),
        client.invalidateQueries({ queryKey: ['smart-albums', picture.user_id] }),
      ]);
    },
  });
  if (faces.isError)
    return (
      <p role="alert" className="text-sm text-destructive">
        读取人脸失败：{errorMessage(faces.error)}{' '}
        <Button size="sm" variant="ghost" onClick={() => void faces.refetch()}>
          重试
        </Button>
      </p>
    );
  if (!faces.data?.length) return null;
  return (
    <section aria-label="识别出的人物" className="space-y-2 border-t border-border pt-5">
      <h3 className="text-sm font-semibold">识别出的人物</h3>
      {faces.data.map((face) => {
        const name = face.person_name || '未命名人物';
        return (
          <div key={face.id} className="flex items-center gap-2.5 min-w-0">
            <FaceAvatar faceId={face.id} className="size-9 shrink-0" />
            {face.person_id ? (
              <Link
                className="min-w-0 flex-1 truncate text-sm hover:text-primary hover:underline"
                onClick={onClose}
                to={`/app?person_id=${face.person_id}&person_name=${encodeURIComponent(name)}`}
              >
                {name}
              </Link>
            ) : (
              <span className="flex-1 text-sm text-muted-foreground">
                {face.decision === 'ignored' ? '已忽略' : '未归类'}
              </span>
            )}
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  size="sm"
                  mode="icon"
                  variant="ghost"
                  disabled={edit.isPending}
                  aria-label={`纠正人脸归属 · ${name}`}
                >
                  <MoreHorizontal />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                {face.person_id && (
                  <DropdownMenuItem
                    onSelect={() =>
                      setPersonCover.mutate({ personId: face.person_id!, faceId: face.id })
                    }
                  >
                    设为此人物封面
                  </DropdownMenuItem>
                )}
                <DropdownMenuItem
                  onSelect={() => edit.mutate({ face, change: { action: 'split' } })}
                >
                  拆分为新人物
                </DropdownMenuItem>
                <DropdownMenuItem onSelect={() => setAssigning(face)}>
                  归入已有其他人物
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={face.decision === 'ignored'}
                  onSelect={() => edit.mutate({ face, change: { action: 'ignore' } })}
                >
                  忽略此路人
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        );
      })}
      {assigning && (
        <PersonMergeDialog
          mode="assign"
          ownerId={picture.user_id}
          excludeIds={faces.data.map((face) => face.person_id)}
          busy={edit.isPending}
          onClose={() => setAssigning(null)}
          onConfirm={(person_id) =>
            edit.mutate({ face: assigning, change: { action: 'assign', person_id } })
          }
        />
      )}
    </section>
  );
}

export function ImageDetailSheet({
  picture,
  albums,
  onClose,
  onUpdated,
  onOpenLightbox,
  onOpenQr,
  onDelete,
  deleteLabel = '移入回收站',
  openShares = false,
}: {
  picture: Picture | null;
  albums?: Album[];
  openShares?: boolean;
  deleteLabel?: string;
  onClose: () => void;
  onUpdated?: (updated: Picture) => void;
  onOpenLightbox?: (picture: Picture) => void;
  onOpenQr?: (picture: Picture) => void;
  onDelete?: (picture: Picture) => void;
}) {
  const me = useMe();
  const client = useQueryClient();
  const [name, setName] = useState('');
  const [albumIds, setAlbumIds] = useState<string[]>([]);
  const [scene, setScene] = useState<PictureScene>('both');
  const [takenAtInput, setTakenAtInput] = useState('');
  const [locationInput, setLocationInput] = useState('');
  const [saving, setSaving] = useState(false);
  const [rotating, setRotating] = useState(false);
  const [previewRev, setPreviewRev] = useState(0);
  const [togglingPublic, setTogglingPublic] = useState(false);

  const [aiCategory, setAiCategory] = useState('other');
  const [aiTagsInput, setAiTagsInput] = useState('');
  const [savingAi, setSavingAi] = useState(false);

  const albumOptions = useMemo(() => buildAlbumTreeOptions(albums || []), [albums]);
  const albumLabelMap = useMemo(
    () => new Map(albumOptions.map((o) => [o.album.id, o.pathLabel])),
    [albumOptions],
  );

  useEffect(() => {
    if (picture) {
      setName(picture.original_name);
      setAlbumIds(initialAlbumIds(picture));
      setScene(picture.scene || 'both');
      setTakenAtInput(toLocalDateTimeInput(picture.taken_at));
      setLocationInput(picture.location_name || '');
      setAiCategory(picture.ai_category || 'other');
      setAiTagsInput((picture.ai_tags || []).join(', '));
    }
  }, [picture]);

  const isOwner = !!picture && picture.user_id === me.data?.user.id;
  const problem = picture ? sharingProblem(picture) : null;
  const canTempShare =
    isOwner &&
    !!picture &&
    !picture.deleted_at &&
    !['blocked', 'review'].includes(picture.moderation_status) &&
    !(
      picture.moderation_hold &&
      ['pending', 'running', 'failed'].includes(picture.moderation_status)
    );

  const exif = picture?.exif_meta;
  const cameraLabel = [exif?.make, exif?.model]
    .filter(Boolean)
    .reduce<string[]>((acc, part) => {
      if (part && !acc.some((existing) => part.toLowerCase().startsWith(existing.toLowerCase()))) {
        return [...acc, part];
      }
      if (part) {
        return [part];
      }
      return acc;
    }, [])
    .join(' ');
  const exposureSpecs = [
    exif?.focal_length != null
      ? `${exif.focal_length}mm${exif.focal_length_35mm ? ` (${exif.focal_length_35mm}mm)` : ''}`
      : null,
    exif?.f_number != null ? `f/${exif.f_number}` : null,
    exif?.exposure_time ? `${exif.exposure_time}` : null,
    exif?.iso != null ? `ISO ${exif.iso}` : null,
  ].filter(Boolean);
  const hasExifCard = !!(cameraLabel || exif?.lens_model || exposureSpecs.length > 0);

  async function handleRotate(direction: 'cw' | 'ccw') {
    if (!picture || !isOwner || rotating) return;
    setRotating(true);
    try {
      const updated = await api<Picture>(`/images/${picture.id}/rotate`, 'POST', {
        direction,
      });
      setPreviewRev((r) => r + 1);
      onUpdated?.(updated);
      await invalidateImageQueries(client);
      toast.success(direction === 'cw' ? '已顺时针旋转 90°' : '已逆时针旋转 90°');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setRotating(false);
    }
  }

  async function handleSaveMeta(e: FormEvent) {
    e.preventDefault();
    if (!picture || !isOwner || saving) return;
    const trimmed = name.trim();
    if (!trimmed) {
      toast.error('图片名称不能为空');
      return;
    }
    setSaving(true);
    try {
      const payload: {
        original_name?: string;
        album_id?: string | null;
        album_ids?: string[];
        scene?: PictureScene;
        taken_at?: string | null;
        location_name?: string | null;
      } = {};
      if (trimmed !== picture.original_name) {
        payload.original_name = trimmed;
      }
      const prevAlbums = initialAlbumIds(picture);
      if (albums !== undefined && !sameIds(albumIds, prevAlbums)) {
        if (albumIds.length <= 1 && prevAlbums.length <= 1) {
          payload.album_id = albumIds[0] ?? null;
        }
        payload.album_ids = albumIds;
      }
      const currentScene = picture.scene || 'both';
      if (scene !== currentScene) {
        payload.scene = scene;
      }
      const prevTakenInput = toLocalDateTimeInput(picture.taken_at);
      if (takenAtInput !== prevTakenInput) {
        if (!takenAtInput) {
          payload.taken_at = null;
        } else {
          const parsed = new Date(takenAtInput);
          if (Number.isNaN(parsed.getTime())) {
            toast.error('拍摄时间格式无效');
            return;
          }
          payload.taken_at = parsed.toISOString();
        }
      }
      const trimmedLoc = locationInput.trim();
      if (trimmedLoc !== (picture.location_name || '')) {
        payload.location_name = trimmedLoc || null;
      }

      if (Object.keys(payload).length === 0) {
        toast.info('未做修改');
        return;
      }
      await api(`/images/${picture.id}`, 'PATCH', payload);
      const updated: Picture = {
        ...picture,
        ...(payload.original_name !== undefined
          ? { original_name: payload.original_name }
          : {}),
        ...(payload.album_ids !== undefined
          ? { album_ids: payload.album_ids, album_id: payload.album_ids[0] ?? null }
          : {}),
        ...(payload.scene !== undefined ? { scene: payload.scene } : {}),
        ...(payload.taken_at !== undefined ? { taken_at: payload.taken_at } : {}),
        ...(payload.location_name !== undefined
          ? { location_name: payload.location_name }
          : {}),
      };
      onUpdated?.(updated);
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['albums'] }),
        client.invalidateQueries({ queryKey: ['images-timeline'] }),
        client.invalidateQueries({ queryKey: ['smart-albums'] }),
      ]);
      toast.success('图片信息已保存');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setSaving(false);
    }
  }

  async function handleSaveClassification(e: FormEvent) {
    e.preventDefault();
    if (!picture || !isOwner || savingAi) return;
    const tags = Array.from(
      new Set(
        aiTagsInput
          .split(/[,，、\s]+/)
          .map((t) => t.trim())
          .filter(Boolean)
          .slice(0, 6),
      ),
    );
    setSavingAi(true);
    try {
      await api(`/images/${picture.id}/classification`, 'PATCH', {
        category: aiCategory,
        tags,
      });
      const updated: Picture = {
        ...picture,
        ai_category: aiCategory,
        ai_tags: tags,
        ai_status: 'manual',
      };
      onUpdated?.(updated);
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['smart-albums'] }),
      ]);
      toast.success('分类与标签已保存');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setSavingAi(false);
    }
  }

  async function handleToggleVisibility(nextPublic: boolean) {
    if (!picture || !isOwner || togglingPublic) return;
    setTogglingPublic(true);
    try {
      await api(`/images/${picture.id}/visibility`, 'PATCH', {
        is_public: nextPublic,
      });
      const updated = { ...picture, is_public: nextPublic };
      onUpdated?.(updated);
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['admin-overview'] }),
      ]);
      toast.success(nextPublic ? '已设为公开访问' : '已设为仅本人可见');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setTogglingPublic(false);
    }
  }

  const previewUrl = picture
    ? (() => {
        const raw = picture.thumbnail_url || picture.url;
        return previewRev ? `${raw}${raw.includes('?') ? '&' : '?'}v=${previewRev}` : raw;
      })()
    : '';

  return (
    <Sheet
      open={!!picture}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent
        side="right"
        className="w-full sm:max-w-md p-0 gap-0 flex flex-col"
      >
        <SheetHeader className="px-6 py-4 border-b border-border">
          <SheetTitle className="truncate pe-6">
            {picture?.original_name || '图片详情'}
          </SheetTitle>
          <SheetDescription>查看属性、调整可见性与复制外链</SheetDescription>
        </SheetHeader>

        {picture && (
          <ScrollArea className="flex-1 min-h-0 px-6 py-5">
            <div className="@container space-y-6 min-w-0">
              {/* Thumbnail Preview */}
              <div className="relative group rounded-xl border border-border bg-muted/50 overflow-hidden aspect-video flex items-center justify-center">
                {picture.deleted_at ? (
                  <span className="text-xs text-muted-foreground">待清理</span>
                ) : ['blocked', 'review'].includes(picture.moderation_status) &&
                  !me.data?.user.is_admin ? (
                  <span className="text-xs text-muted-foreground px-4 text-center">
                    {picture.moderation_reason || '受审核限制'}
                  </span>
                ) : picture.media_kind === 'video' ? (
                  <video key={picture.id} src={picture.url} poster={picture.thumbnail_url} controls playsInline className="max-h-full max-w-full object-contain" />
                ) : (
                  <img
                    src={previewUrl}
                    alt={picture.original_name}
                    className="max-h-full max-w-full object-contain"
                  />
                )}
                {onOpenLightbox && !picture.deleted_at && (
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => onOpenLightbox(picture)}
                    className={cn('absolute end-2.5 opacity-90 shadow-sm', picture.media_kind === 'video' ? 'top-2.5' : 'bottom-2.5')}
                  >
                    <Maximize2 />
                    大图预览
                  </Button>
                )}
              </div>

              {(canUseAiReference(picture, me.data?.user.id) ||
                (isOwner && !picture.deleted_at)) && (
                <div className="flex flex-wrap items-center gap-2">
                  {canUseAiReference(picture, me.data?.user.id) && (
                    <Button asChild size="sm" variant="outline">
                      <Link to={`/app/ai?ref=${picture.id}`} onClick={onClose}>
                        <Sparkles />
                        AI 微调
                      </Link>
                    </Button>
                  )}
                  {isOwner && !picture.deleted_at && (
                    <>
                      <Button
                        size="sm"
                        variant="outline"
                        aria-pressed={!!picture.is_favorite}
                        disabled={saving || rotating}
                        onClick={async () => {
                          setSaving(true);
                          try {
                            await setPictureFavorite(
                              client,
                              [picture],
                              !picture.is_favorite,
                            );
                            onUpdated?.({
                              ...picture,
                              is_favorite: !picture.is_favorite,
                            });
                          } catch (error) {
                            toast.error(errorMessage(error));
                          } finally {
                            setSaving(false);
                          }
                        }}
                      >
                        <Star
                          className={picture.is_favorite ? 'fill-current' : undefined}
                        />
                        {picture.is_favorite ? '取消收藏' : '收藏'}
                      </Button>
                      {picture.media_kind !== 'video' && <>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={rotating || saving}
                        title="逆时针旋转 90°"
                        onClick={() => void handleRotate('ccw')}
                      >
                        <RotateCcw />
                        左旋
                      </Button>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={rotating || saving}
                        title="顺时针旋转 90°"
                        onClick={() => void handleRotate('cw')}
                      >
                        <RotateCw />
                        右旋
                      </Button>
                      </>}
                    </>
                  )}
                </div>
              )}

              {/* Visibility Switch (Owner) */}
              {isOwner && !picture.deleted_at && (
                <div className="flex items-center justify-between gap-3 rounded-xl border border-border bg-muted/30 p-3.5 min-w-0">
                  <div className="flex items-center gap-2.5 min-w-0">
                    {picture.is_public ? (
                      <Globe className="size-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
                    ) : (
                      <Lock className="size-4 text-muted-foreground shrink-0" />
                    )}
                    <div className="min-w-0">
                      <p className="text-sm font-medium text-mono">公开外链访问</p>
                      <p className="text-xs text-muted-foreground">
                        {picture.is_public
                          ? '持有链接的访客可查看此图'
                          : '私有状态，仅你本人与管理员可见'}
                      </p>
                    </div>
                  </div>
                  <Switch
                    className="shrink-0"
                    checked={picture.is_public}
                    disabled={
                      togglingPublic ||
                      ['blocked', 'review'].includes(picture.moderation_status)
                    }
                    onCheckedChange={(v) => void handleToggleVisibility(v)}
                    aria-label="公开外链访问"
                  />
                </div>
              )}

              {/* Camera EXIF Card */}
              {hasExifCard && (
                <div className="rounded-xl border border-border bg-muted/25 p-3.5 space-y-2 text-xs min-w-0">
                  <div className="flex items-center gap-1.5 font-semibold text-mono">
                    <Camera className="size-3.5 text-primary shrink-0" />
                    <span className="truncate">
                      {cameraLabel || '相机拍摄信息'}
                    </span>
                  </div>
                  {exif?.lens_model && (
                    <p className="text-muted-foreground truncate" title={exif.lens_model}>
                      镜头：{exif.lens_model}
                    </p>
                  )}
                  {exposureSpecs.length > 0 && (
                    <div className="flex flex-wrap gap-1.5 pt-0.5">
                      {exposureSpecs.map((spec) => (
                        <Badge
                          key={spec}
                          size="xs"
                          variant="secondary"
                          appearance="light"
                          className="tabular-nums"
                        >
                          {spec}
                        </Badge>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {/* Metadata Grid */}
              <div className="grid grid-cols-2 gap-3 rounded-xl border border-border p-3.5 text-xs min-w-0">
                <div className="min-w-0">
                  <span className="text-muted-foreground block">分辨率</span>
                  <span className="font-medium text-mono tabular-nums">
                    {picture.width} × {picture.height}
                  </span>
                </div>
                <div className="min-w-0">
                  <span className="text-muted-foreground block">文件体积</span>
                  <span className="font-medium text-mono tabular-nums">
                    {size(picture.size_bytes)}
                  </span>
                </div>
                <div className="min-w-0">
                  <span className="text-muted-foreground block">格式</span>
                  <span className="font-medium text-mono truncate block">
                    {picture.content_type || 'image/*'}
                  </span>
                </div>
                <div className="min-w-0">
                  <span className="text-muted-foreground block">上传时间</span>
                  <span className="font-medium text-mono tabular-nums">
                    {formatDateTime(picture.created_at)}
                  </span>
                </div>
                {picture.storage_name && <div className="min-w-0"><span className="block text-muted-foreground">所在存储实例</span><span className="break-all">{picture.storage_name}</span></div>}
                {picture.media_kind === 'video' && <div><span className="block text-muted-foreground">视频时长</span><span className="tabular-nums">{formatDuration(picture.duration_ms ?? undefined) || '未知'}</span></div>}
                {picture.taken_at && (
                  <div className="min-w-0">
                    <span className="text-muted-foreground block">拍摄时间</span>
                    <span className="font-medium text-mono tabular-nums">
                      {formatDateTime(picture.taken_at)}
                    </span>
                  </div>
                )}
                {picture.location_name && (
                  <div className="min-w-0">
                    <span className="text-muted-foreground block">拍摄地点</span>
                    <span className="font-medium text-mono inline-flex items-center gap-1 max-w-full">
                      <MapPin className="size-3 text-primary shrink-0" />
                      <span className="truncate" title={picture.location_name}>
                        {picture.location_name}
                      </span>
                    </span>
                  </div>
                )}
                <div className="min-w-0">
                  <span className="text-muted-foreground block">审核状态</span>
                  <Badge
                    size="xs"
                    appearance="light"
                    variant={reviewBadgeVariant(picture.moderation_status)}
                    className="mt-0.5"
                  >
                    {REVIEW_LABELS[picture.moderation_status] ||
                      picture.moderation_status}
                  </Badge>
                </div>
                <div className="min-w-0">
                  <span className="text-muted-foreground block">所属空间</span>
                  <span className="font-medium text-mono truncate block">
                    {SCENE_LABELS[picture.scene || 'both']}
                  </span>
                </div>
                {(picture.username || me.data?.user.is_admin) && (
                  <div className="min-w-0">
                    <span className="text-muted-foreground block">所属用户</span>
                    <span className="font-medium text-mono truncate block">
                      {picture.username || me.data?.user.username || picture.user_id}
                    </span>
                  </div>
                )}
              </div>

              {isOwner && !picture.deleted_at && picture.media_kind !== 'video' && (
                <ImageFaces key={picture.id} picture={picture} onClose={onClose} />
              )}

              {/* Edit Name, Multi-Albums, Scene, TakenAt & Location (Owner) */}
              {isOwner && !picture.deleted_at && (
                <form
                  onSubmit={(e) => void handleSaveMeta(e)}
                  className="space-y-3.5 border-t border-border pt-5 min-w-0"
                >
                  <div className="space-y-2 min-w-0">
                    <Label htmlFor="detail-image-name">展示名称</Label>
                    <Input
                      id="detail-image-name"
                      value={name}
                      onChange={(e) => setName(e.target.value)}
                      maxLength={200}
                      required
                    />
                  </div>

                  <div className="grid grid-cols-1 @md:grid-cols-2 gap-2.5">
                    {albums && (
                      <div className="space-y-1.5 min-w-0">
                        <Label className="text-xs">所属相册（可多选）</Label>
                        <Popover>
                          <PopoverTrigger asChild>
                            <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              aria-label="所属相册"
                              className="w-full justify-between font-normal min-w-0"
                            >
                              <span className="truncate">
                                {albumIds.length === 0
                                  ? '不放入相册'
                                  : albumIds.length === 1
                                    ? albumLabelMap.get(albumIds[0]) || '已选 1 个相册'
                                    : `已加入 ${albumIds.length} 个相册`}
                              </span>
                              <ChevronsUpDown className="size-3.5 opacity-60 shrink-0" />
                            </Button>
                          </PopoverTrigger>
                          <PopoverContent align="start" className="w-64 p-2 space-y-1">
                            <button
                              type="button"
                              onClick={() => setAlbumIds([])}
                              className="cursor-pointer w-full text-start rounded-md px-2 py-1.5 text-xs hover:bg-accent text-muted-foreground"
                            >
                              清空相册归属（不放入相册）
                            </button>
                            <div className="max-h-52 overflow-y-auto space-y-0.5 pt-1 border-t border-border">
                              {albumOptions.length === 0 ? (
                                <p className="px-2 py-2 text-xs text-muted-foreground">
                                  暂无相册
                                </p>
                              ) : (
                                albumOptions.map(({ album, pathLabel }) => {
                                  const checked = albumIds.includes(album.id);
                                  const savedInAlbum = initialAlbumIds(picture).includes(album.id);
                                  const isCover = album.cover_image_id === picture.id;
                                  return (
                                    <div
                                      key={album.id}
                                      className="flex items-center justify-between gap-1.5 rounded-md px-2 py-1.5 text-xs hover:bg-accent min-w-0"
                                    >
                                      <label className="flex items-center gap-2 cursor-pointer select-none min-w-0 flex-1">
                                        <Checkbox
                                          size="sm"
                                          checked={checked}
                                          onCheckedChange={(v) =>
                                            setAlbumIds((prev) =>
                                              v === true
                                                ? [...prev, album.id]
                                                : prev.filter((id) => id !== album.id),
                                            )
                                          }
                                        />
                                        <span className="truncate" title={pathLabel}>
                                          {pathLabel}
                                        </span>
                                      </label>
                                      {savedInAlbum && (
                                        <button
                                          type="button"
                                          disabled={isCover}
                                          onClick={() => {
                                            void api(`/albums/${album.id}`, 'PATCH', {
                                              name: album.name,
                                              description: album.description,
                                              cover_image_id: picture.id,
                                            })
                                              .then(async () => {
                                                await client.invalidateQueries({ queryKey: ['albums'] });
                                                toast.success(`已设为「${album.name}」相册封面`);
                                              })
                                              .catch((err) => toast.error(errorMessage(err)));
                                          }}
                                          className={cn(
                                            'shrink-0 rounded px-1.5 py-0.5 text-[11px] transition-colors',
                                            isCover
                                              ? 'text-primary font-medium'
                                              : 'cursor-pointer text-muted-foreground hover:text-primary hover:bg-background',
                                          )}
                                        >
                                          {isCover ? '当前封面' : '设为封面'}
                                        </button>
                                      )}
                                    </div>
                                  );
                                })
                              )}
                            </div>
                          </PopoverContent>
                        </Popover>
                      </div>
                    )}

                    <div className="space-y-1.5 min-w-0">
                      <Label className="text-xs">归属空间</Label>
                      <Select
                        value={scene}
                        onValueChange={(v) => setScene(v as PictureScene)}
                      >
                        <SelectTrigger size="sm" aria-label="归属空间">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="both">相册 + 图床双栖</SelectItem>
                          <SelectItem value="album">仅家庭相册</SelectItem>
                          <SelectItem value="hosting">仅图床外链</SelectItem>
                        </SelectContent>
                      </Select>
                    </div>
                  </div>

                  <div className="grid grid-cols-1 @md:grid-cols-2 gap-2.5">
                    <div className="space-y-1.5 min-w-0">
                      <Label htmlFor="detail-taken-at" className="text-xs">
                        拍摄时间
                      </Label>
                      <Input
                        id="detail-taken-at"
                        variant="sm"
                        type="datetime-local"
                        value={takenAtInput}
                        onChange={(e) => setTakenAtInput(e.target.value)}
                      />
                    </div>
                    <div className="space-y-1.5 min-w-0">
                      <Label htmlFor="detail-location-name" className="text-xs">
                        拍摄地点
                      </Label>
                      <Input
                        id="detail-location-name"
                        variant="sm"
                        maxLength={120}
                        placeholder="如：上海外滩"
                        value={locationInput}
                        onChange={(e) => setLocationInput(e.target.value)}
                      />
                    </div>
                  </div>

                  <Button type="submit" size="sm" disabled={saving}>
                    {saving ? '保存中…' : '保存更改'}
                  </Button>
                </form>
              )}

              {/* AI Category & Semantic Tags (Owner) */}
              {isOwner && !picture.deleted_at && (
                <form
                  onSubmit={(e) => void handleSaveClassification(e)}
                  className="space-y-3 border-t border-border pt-5"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-xs font-semibold uppercase tracking-wider text-muted-foreground flex items-center gap-1.5">
                      <Sparkles className="size-3.5" />
                      智能分类与检索标签
                    </span>
                    {picture.ai_status === 'manual' && (
                      <Badge size="xs" variant="info" appearance="light">
                        已手动锁定
                      </Badge>
                    )}
                  </div>

                  {picture.ai_tags && picture.ai_tags.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {picture.ai_tags.map((tag) => (
                        <Badge
                          key={tag}
                          size="xs"
                          variant="secondary"
                          appearance="light"
                        >
                          #{tag}
                        </Badge>
                      ))}
                    </div>
                  )}

                  <div className="grid grid-cols-1 @md:grid-cols-2 gap-2.5">
                    <div className="space-y-1.5 min-w-0">
                      <Label className="text-xs">主分类</Label>
                      <Select value={aiCategory} onValueChange={setAiCategory}>
                        <SelectTrigger size="sm" aria-label="智能分类">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {Object.entries(AI_CATEGORY_LABELS).map(([key, label]) => (
                            <SelectItem key={key} value={key}>
                              {label}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </div>
                    <div className="space-y-1.5 min-w-0">
                      <Label htmlFor="detail-ai-tags" className="text-xs">
                        标签（逗号分隔，最多6个）
                      </Label>
                      <Input
                        id="detail-ai-tags"
                        variant="sm"
                        value={aiTagsInput}
                        onChange={(e) => setAiTagsInput(e.target.value)}
                        placeholder="如：海边, 日落, 截图"
                      />
                    </div>
                  </div>

                  <Button
                    type="submit"
                    size="sm"
                    variant="outline"
                    disabled={savingAi}
                  >
                    {savingAi ? '保存中…' : '保存分类标签'}
                  </Button>
                </form>
              )}

              {/* Quick Link Copy Section */}
              <div className="space-y-2.5 border-t border-border pt-5">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
                    快速复制外链
                  </span>
                  {onOpenQr && !problem && (
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => onOpenQr(picture)}
                    >
                      <QrCode />
                      二维码
                    </Button>
                  )}
                </div>

                {problem ? (
                  <p className="text-xs text-muted-foreground rounded-lg bg-muted/60 p-3">
                    {problem}
                  </p>
                ) : (
                  <div className="grid grid-cols-2 gap-2 min-w-0">
                    {LINK_FORMATS.map(([fmt, label]) => (
                      <Button
                        key={fmt}
                        size="sm"
                        variant="outline"
                        title={label}
                        className="min-w-0 justify-start text-xs"
                        onClick={() =>
                          void copyTextToClipboard(
                            imageLink(picture, fmt),
                            `${label} 已复制`,
                          )
                        }
                      >
                        <Copy className="size-3.5 shrink-0" />
                        <span className="truncate">{label}</span>
                      </Button>
                    ))}
                  </div>
                )}
              </div>

              {/* Full-Mode Private Share Section */}
              {isOwner &&
                !picture.deleted_at &&
                (canTempShare || (picture.active_shares ?? 0) > 0) && (
                  <SingleImageShareSection
                    key={picture.id}
                    imageId={picture.id}
                    initiallyExpanded={openShares}
                    canCreate={canTempShare}
                  />
                )}

              {/* Footer Actions */}
              <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-5">
                {!picture.deleted_at && (
                  <div className="flex flex-wrap items-center gap-2">
                    <Button size="sm" variant="outline" asChild>
                      <a href={picture.url} target="_blank" rel="noreferrer">
                        <ExternalLink />
                        新窗口打开原图
                      </a>
                    </Button>
                    <Button size="sm" variant="outline" asChild>
                      <a href={picture.url} download={picture.original_name}>
                        <Download />
                        下载原图
                      </a>
                    </Button>
                  </div>
                )}
                {onDelete && (
                  <Button
                    size="sm"
                    variant="destructive"
                    className="ms-auto"
                    onClick={() => {
                      onClose();
                      onDelete(picture);
                    }}
                  >
                    <Trash2 />
                    {deleteLabel}
                  </Button>
                )}
              </div>
            </div>
          </ScrollArea>
        )}
      </SheetContent>
    </Sheet>
  );
}
