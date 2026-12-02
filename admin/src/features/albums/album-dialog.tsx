import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { StorageSelect } from '@/components/storage-select';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Textarea } from '@/components/ui/textarea';
import { buildAlbumTreeOptions, getMaxSubtreeDepth } from '@/lib/albums-tree';
import { api, errorMessage, type Album } from '@/lib/api';

export function AlbumDialog({
  open,
  album,
  defaultParentId = null,
  allAlbums = [],
  onClose,
  onSaved,
}: {
  open: boolean;
  album?: Album;
  defaultParentId?: string | null;
  allAlbums?: Album[];
  onClose: () => void;
  onSaved: (album: Album) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [parentId, setParentId] = useState<string>('root');
  const [storageId, setStorageId] = useState<string>();
  const client = useQueryClient();

  useEffect(() => {
    if (open) {
      setParentId(album?.parent_id || defaultParentId || 'root');
      setStorageId(album?.default_storage_id ?? undefined);
    }
  }, [open, album, defaultParentId]);

  const subtreeDepth = album ? getMaxSubtreeDepth(allAlbums, album.id) : 1;
  const maxParentDepth = Math.max(0, 5 - subtreeDepth);
  const parentOptions = useMemo(
    () =>
      maxParentDepth > 0
        ? buildAlbumTreeOptions(allAlbums, album?.id, maxParentDepth)
        : [],
    [allAlbums, album?.id, maxParentDepth],
  );

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const values = new FormData(event.currentTarget);
    const resolvedParent = parentId === 'root' ? null : parentId;
    const payload: Record<string, unknown> = {
      name: values.get('name'),
      description: values.get('description'),
    };
    if (storageId !== (album?.default_storage_id ?? undefined)) payload.default_storage_id = storageId ?? null;
    if (album) {
      if ((album.parent_id ?? null) !== resolvedParent) {
        payload.parent_id = resolvedParent;
      }
    } else if (resolvedParent) {
      payload.parent_id = resolvedParent;
    }

    setBusy(true);
    try {
      const saved = await api<Album>(
        album ? `/albums/${album.id}` : '/albums',
        album ? 'PATCH' : 'POST',
        payload,
      );
      await client.invalidateQueries({ queryKey: ['albums'] });
      toast.success(album ? '相册已更新' : '相册已创建');
      onClose();
      onSaved(saved);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  if (!open) {
    return null;
  }

  return (
    <Dialog
      open
      onOpenChange={(value) => {
        if (!value && !busy) onClose();
      }}
    >
      <DialogContent
        className="sm:max-w-[460px] max-h-[calc(100dvh-2rem)] overflow-y-auto"
        onEscapeKeyDown={(e) => {
          if (busy) e.preventDefault();
        }}
        onPointerDownOutside={(e) => {
          if (busy) e.preventDefault();
        }}
      >
        <DialogHeader>
          <DialogTitle>
            {album
              ? '编辑相册'
              : defaultParentId
                ? '创建子相册'
                : '创建相册'}
          </DialogTitle>
          <DialogDescription>
            {album
              ? '更新相册名称、简介或所在层级目录'
              : '创建相册或子相册（最多支持 5 层文件夹嵌套）'}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="album-name-input">名称</Label>
            <Input
              id="album-name-input"
              name="name"
              required
              maxLength={100}
              defaultValue={album?.name || ''}
              placeholder="例如：旅行摄影、博客配图、产品设计"
              disabled={busy}
            />
          </div>

          {allAlbums.length > 0 && (
            <div className="space-y-2">
              <Label>上级相册（文件夹层级）</Label>
              <Select
                value={parentId}
                onValueChange={setParentId}
                disabled={busy}
              >
                <SelectTrigger aria-label="上级相册">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="root">顶层根目录（无上级）</SelectItem>
                  {parentOptions.map(({ album: item, pathLabel }) => (
                    <SelectItem key={item.id} value={item.id}>
                      {pathLabel}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}

          <div className="space-y-2">
            <Label htmlFor="album-desc-input">描述（选填）</Label>
            <Textarea
              id="album-desc-input"
              name="description"
              maxLength={500}
              rows={3}
              defaultValue={album?.description || ''}
              placeholder="简要记录相册用途…"
              disabled={busy}
            />
          </div>

          <StorageSelect value={storageId} onChange={setStorageId} multipleOnly />
          <DialogFooter className="gap-2">
            <Button
              type="button"
              variant="outline"
              disabled={busy}
              onClick={onClose}
            >
              取消
            </Button>
            <Button type="submit" disabled={busy}>
              {busy ? '保存中…' : album ? '保存' : '创建相册'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
