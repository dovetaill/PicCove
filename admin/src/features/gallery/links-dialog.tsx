import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  BatchLinksPanel,
  copyTextToClipboard,
} from '@/features/uploads/batch-links-panel';
import type { Picture } from '@/lib/api';

export { copyTextToClipboard };

export function LinksDialog({
  pictures,
  all = false,
  onClose,
}: {
  pictures: Picture[];
  all?: boolean;
  onClose: () => void;
}) {
  if (pictures.length === 0) {
    return null;
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent className="sm:max-w-[680px] max-h-[calc(100dvh-2rem)] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>复制图片外链</DialogTitle>
          <DialogDescription className="truncate">
            {pictures.length === 1
              ? pictures[0].original_name
              : `已选 ${pictures.length} 张图片，按排列顺序逐行输出外链`}
          </DialogDescription>
        </DialogHeader>

        <BatchLinksPanel
          pictures={pictures}
          all={all}
          preserveFormatOnChange={false}
          dialogMode
        />
      </DialogContent>
    </Dialog>
  );
}
