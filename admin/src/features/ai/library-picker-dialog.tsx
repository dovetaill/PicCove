import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import {
  api,
  canUseAiReference,
  errorMessage,
  type Page,
  type Picture,
} from '@/lib/api';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';

export function LibraryPickerDialog({
  ownerId,
  onClose,
  onSelect,
}: {
  ownerId: string;
  onClose: () => void;
  onSelect: (picture: Picture) => void;
}) {
  const [page, setPage] = useState(1);
  const [query, setQuery] = useState('');
  const images = useQuery({
    queryKey: ['images', 'ai-picker', ownerId, page, query],
    queryFn: ({ signal }) =>
      api<Page<Picture>>(
        `/images?page=${page}&q=${encodeURIComponent(query)}`,
        'GET',
        undefined,
        signal,
      ),
  });
  const pictures = images.data?.items.filter((picture) =>
    canUseAiReference(picture, ownerId),
  );
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent className="max-h-[90dvh] gap-4 sm:max-w-2xl">
        <DialogHeader className="mb-0">
          <DialogTitle>从图库选图</DialogTitle>
          <DialogDescription>
            选择一张图片作为本轮创作的参考图。
          </DialogDescription>
        </DialogHeader>
        <Input
          aria-label="搜索图库"
          placeholder="搜索图片名称或关键词"
          value={query}
          onChange={(event) => {
            setPage(1);
            setQuery(event.target.value);
          }}
        />
        <div className="min-h-0 overflow-y-auto">
          {images.isPending && (
            <p role="status" className="py-6 text-center text-sm">
              正在读取图库…
            </p>
          )}
          {images.isError && (
            <p role="alert" className="text-sm text-destructive">
              {errorMessage(images.error)}
            </p>
          )}
          {pictures?.length === 0 && (
            <p className="py-6 text-center text-sm text-muted-foreground">
              本页没有可选图片
            </p>
          )}
          <div className="grid grid-cols-3 gap-3 sm:grid-cols-4">
            {pictures?.map((picture) => (
              <button
                key={picture.id}
                type="button"
                className="min-w-0 cursor-pointer rounded-lg p-1 text-start hover:bg-accent focus-visible:outline-primary"
                onClick={() => {
                  onSelect(picture);
                  onClose();
                }}
              >
                <img
                  className="aspect-square w-full rounded-md bg-muted object-cover"
                  src={picture.thumbnail_url || picture.url}
                  alt=""
                  loading="lazy"
                />
                <span className="mt-1 block truncate text-xs">
                  {picture.original_name}
                </span>
              </button>
            ))}
          </div>
        </div>
        <div className="flex items-center justify-end gap-3 text-xs text-muted-foreground">
          <Button
            size="sm"
            variant="outline"
            disabled={page === 1}
            onClick={() => setPage(page - 1)}
          >
            上一页
          </Button>
          第 {page} 页
          <Button
            size="sm"
            variant="outline"
            disabled={!images.data?.has_more}
            onClick={() => setPage(page + 1)}
          >
            下一页
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
