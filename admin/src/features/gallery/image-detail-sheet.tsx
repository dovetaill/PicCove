import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Copy,
  ExternalLink,
  Globe,
  Lock,
  MapPin,
  Maximize2,
  MoreHorizontal,
  QrCode,
  Sparkles,
  Star,
  Trash2,
} from 'lucide-react';
import { Link } from 'react-router-dom';
import { toast } from 'sonner';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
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
  canUseAiReference,
  errorMessage,
  imageLink,
  LINK_FORMATS,
  REVIEW_LABELS,
  reviewBadgeVariant,
  sharingProblem,
  size,
  useMe,
  type Album,
  type ImageFaceAction,
  type ImageFaceItem,
  type Picture,
} from '@/lib/api';
import { formatDateTime } from '@/lib/utils';
import { copyTextToClipboard, setPictureFavorite } from '@/lib/image-actions';
import { SingleImageShareSection } from './share-config-popover';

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
  if (faces.isError) return (
    <p role="alert" className="text-sm text-destructive">
      读取人脸失败：{errorMessage(faces.error)} <Button size="sm" variant="ghost" onClick={() => void faces.refetch()}>重试</Button>
    </p>
  );
  if (!faces.data?.length) return null;
  return (
    <section aria-label="识别出的人物" className="space-y-2 border-t border-border pt-5">
      <h3 className="text-sm font-semibold">识别出的人物</h3>
      {faces.data.map((face) => {
        const name = face.person_name || '未命名人物';
        return (
          <div key={face.id} className="flex items-center gap-2.5">
            <FaceAvatar faceId={face.id} className="size-9" />
            {face.person_id ? (
              <Link className="min-w-0 flex-1 truncate text-sm hover:text-primary hover:underline" onClick={onClose}
                to={`/app?person_id=${face.person_id}&person_name=${encodeURIComponent(name)}`}>{name}</Link>
            ) : <span className="flex-1 text-sm text-muted-foreground">{face.decision === 'ignored' ? '已忽略' : '未归类'}</span>}
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button size="sm" mode="icon" variant="ghost" disabled={edit.isPending} aria-label={`纠正人脸归属 · ${name}`}><MoreHorizontal /></Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                <DropdownMenuItem onSelect={() => edit.mutate({ face, change: { action: 'split' } })}>拆分为新人物</DropdownMenuItem>
                <DropdownMenuItem onSelect={() => setAssigning(face)}>归入已有其他人物</DropdownMenuItem>
                <DropdownMenuItem disabled={face.decision === 'ignored'}
                  onSelect={() => edit.mutate({ face, change: { action: 'ignore' } })}>忽略此路人</DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        );
      })}
      {assigning && (
        <PersonMergeDialog mode="assign" ownerId={picture.user_id} excludeIds={faces.data.map((face) => face.person_id)}
          busy={edit.isPending} onClose={() => setAssigning(null)}
          onConfirm={(person_id) => edit.mutate({ face: assigning, change: { action: 'assign', person_id } })} />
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
  openShares = false,
}: {
  picture: Picture | null;
  albums?: Album[];
  openShares?: boolean;
  onClose: () => void;
  onUpdated?: (updated: Picture) => void;
  onOpenLightbox?: (picture: Picture) => void;
  onOpenQr?: (picture: Picture) => void;
  onDelete?: (picture: Picture) => void;
}) {
  const me = useMe();
  const client = useQueryClient();
  const [name, setName] = useState('');
  const [albumId, setAlbumId] = useState('none');
  const [saving, setSaving] = useState(false);
  const [togglingPublic, setTogglingPublic] = useState(false);

  const [aiCategory, setAiCategory] = useState('other');
  const [aiTagsInput, setAiTagsInput] = useState('');
  const [savingAi, setSavingAi] = useState(false);

  const albumOptions = useMemo(
    () => buildAlbumTreeOptions(albums || []),
    [albums],
  );

  useEffect(() => {
    if (picture) {
      setName(picture.original_name);
      setAlbumId(picture.album_id || 'none');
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
      const nextAlbum = albumId === 'none' ? null : albumId;
      const payload: { original_name?: string; album_id?: string | null } = {};
      if (trimmed !== picture.original_name) {
        payload.original_name = trimmed;
      }
      if (albums !== undefined && nextAlbum !== picture.album_id) {
        payload.album_id = nextAlbum;
      }
      if (Object.keys(payload).length === 0) {
        toast.info('未做修改');
        return;
      }
      await api(`/images/${picture.id}`, 'PATCH', payload);
      const updated = {
        ...picture,
        ...(payload.original_name !== undefined
          ? { original_name: payload.original_name }
          : {}),
        ...(payload.album_id !== undefined
          ? { album_id: payload.album_id }
          : {}),
      };
      onUpdated?.(updated);
      await Promise.all([
        client.invalidateQueries({ queryKey: ['images'] }),
        client.invalidateQueries({ queryKey: ['albums'] }),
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
          <ScrollArea className="flex-1 px-6 py-5">
            <div className="space-y-6">
              {/* Thumbnail Preview */}
              <div className="relative group rounded-xl border border-border bg-muted/50 overflow-hidden aspect-video flex items-center justify-center">
                {picture.deleted_at ? (
                  <span className="text-xs text-muted-foreground">待清理</span>
                ) : ['blocked', 'review'].includes(picture.moderation_status) &&
                  !me.data?.user.is_admin ? (
                  <span className="text-xs text-muted-foreground px-4 text-center">
                    {picture.moderation_reason || '受审核限制'}
                  </span>
                ) : (
                  <img
                    src={picture.thumbnail_url || picture.url}
                    alt={picture.original_name}
                    className="max-h-full max-w-full object-contain"
                  />
                )}
                {onOpenLightbox && !picture.deleted_at && (
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => onOpenLightbox(picture)}
                    className="absolute bottom-2.5 end-2.5 opacity-90 shadow-sm"
                  >
                    <Maximize2 />
                    大图预览
                  </Button>
                )}
              </div>

              {canUseAiReference(picture, me.data?.user.id) && (
                <Button asChild size="sm" variant="outline" className="me-2">
                  <Link to={`/app/ai?ref=${picture.id}`} onClick={onClose}><Sparkles />AI 微调</Link>
                </Button>
              )}
              {isOwner && !picture.deleted_at && <Button size="sm" variant="outline" aria-pressed={!!picture.is_favorite} disabled={saving}
                onClick={async () => {
                  setSaving(true);
                  try {
                    await setPictureFavorite(client, [picture], !picture.is_favorite);
                    onUpdated?.({ ...picture, is_favorite: !picture.is_favorite });
                  } catch (error) { toast.error(errorMessage(error)); }
                  finally { setSaving(false); }
                }}>
                <Star className={picture.is_favorite ? 'fill-current' : undefined} />{picture.is_favorite ? '取消收藏' : '收藏'}
              </Button>}
              {/* Visibility Switch (Owner) */}
              {isOwner && !picture.deleted_at && (
                <div className="flex items-center justify-between gap-3 rounded-xl border border-border bg-muted/30 p-3.5">
                  <div className="flex items-center gap-2.5">
                    {picture.is_public ? (
                      <Globe className="size-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
                    ) : (
                      <Lock className="size-4 text-muted-foreground shrink-0" />
                    )}
                    <div>
                      <p className="text-sm font-medium text-mono">公开外链访问</p>
                      <p className="text-xs text-muted-foreground">
                        {picture.is_public
                          ? '持有链接的访客可查看此图'
                          : '私有状态，仅你本人与管理员可见'}
                      </p>
                    </div>
                  </div>
                  <Switch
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

              {/* Metadata Grid */}
              <div className="grid grid-cols-2 gap-3 rounded-xl border border-border p-3.5 text-xs">
                <div>
                  <span className="text-muted-foreground block">分辨率</span>
                  <span className="font-medium text-mono tabular-nums">
                    {picture.width} × {picture.height}
                  </span>
                </div>
                <div>
                  <span className="text-muted-foreground block">文件体积</span>
                  <span className="font-medium text-mono tabular-nums">
                    {size(picture.size_bytes)}
                  </span>
                </div>
                <div>
                  <span className="text-muted-foreground block">格式</span>
                  <span className="font-medium text-mono">
                    {picture.content_type || 'image/*'}
                  </span>
                </div>
                <div>
                  <span className="text-muted-foreground block">上传时间</span>
                  <span className="font-medium text-mono tabular-nums">
                    {formatDateTime(picture.created_at)}
                  </span>
                </div>
                {picture.taken_at && (
                  <div>
                    <span className="text-muted-foreground block">拍摄时间</span>
                    <span className="font-medium text-mono tabular-nums">
                      {formatDateTime(picture.taken_at)}
                    </span>
                  </div>
                )}
                {picture.location_name && (
                  <div>
                    <span className="text-muted-foreground block">拍摄地点</span>
                    <span className="font-medium text-mono inline-flex items-center gap-1">
                      <MapPin className="size-3 text-primary" />
                      {picture.location_name}
                    </span>
                  </div>
                )}
                <div>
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
                {(picture.username || me.data?.user.is_admin) && (
                  <div>
                    <span className="text-muted-foreground block">所属用户</span>
                    <span className="font-medium text-mono truncate block">
                      {picture.username || me.data?.user.username || picture.user_id}
                    </span>
                  </div>
                )}
              </div>

              {isOwner && !picture.deleted_at && <ImageFaces key={picture.id} picture={picture} onClose={onClose} />}

              {/* Edit Name & Album (Owner) */}
              {isOwner && !picture.deleted_at && (
                <form
                  onSubmit={(e) => void handleSaveMeta(e)}
                  className="space-y-3.5 border-t border-border pt-5"
                >
                  <div className="space-y-2">
                    <Label htmlFor="detail-image-name">展示名称</Label>
                    <Input
                      id="detail-image-name"
                      value={name}
                      onChange={(e) => setName(e.target.value)}
                      maxLength={200}
                      required
                    />
                  </div>
                  {albums && (
                    <div className="space-y-2">
                      <Label>所属相册</Label>
                      <Select value={albumId} onValueChange={setAlbumId}>
                        <SelectTrigger aria-label="所属相册">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="none">不放入相册</SelectItem>
                          {albumOptions.map(({ album, pathLabel }) => (
                            <SelectItem key={album.id} value={album.id}>
                              {pathLabel}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </div>
                  )}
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

                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                    <div className="space-y-1.5">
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
                    <div className="space-y-1.5">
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
                  <div className="grid grid-cols-2 gap-2">
                    {LINK_FORMATS.map(([fmt, label]) => (
                      <Button
                        key={fmt}
                        size="sm"
                        variant="outline"
                        className="justify-start text-xs truncate"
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
              {isOwner && !picture.deleted_at && (canTempShare || (picture.active_shares ?? 0) > 0) && (
                <SingleImageShareSection
                  key={picture.id}
                  imageId={picture.id}
                  initiallyExpanded={openShares}
                  canCreate={canTempShare}
                />
              )}

              {/* Footer Actions */}
              <div className="flex items-center justify-between gap-2 border-t border-border pt-5">
                {!picture.deleted_at && (
                  <Button size="sm" variant="outline" asChild>
                    <a href={picture.url} target="_blank" rel="noreferrer">
                      <ExternalLink />
                      新窗口打开原图
                    </a>
                  </Button>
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
                    永久删除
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
