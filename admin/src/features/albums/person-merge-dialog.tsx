import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { UserCircle2 } from 'lucide-react';
import { Button } from '@/components/ui/button';
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from '@/components/ui/dialog';
import { api, errorMessage, type PersonCluster } from '@/lib/api';
import { cn } from '@/lib/utils';

export function FaceAvatar({ faceId, className }: { faceId: string | null; className: string }) {
  return (
    <span className={cn('relative inline-flex shrink-0 items-center justify-center overflow-hidden rounded-full bg-muted text-muted-foreground', className)}>
      <UserCircle2 className="size-1/2" aria-hidden />
      {faceId && (
        <img key={faceId} src={`/api/v1/faces/${faceId}/thumbnail`} alt="" loading="lazy"
          className="absolute inset-0 size-full object-cover" onError={(e) => { e.currentTarget.hidden = true; }} />
      )}
    </span>
  );
}

export function PersonMergeDialog({ ownerId, excludeIds, mode, busy, onConfirm, onClose }: {
  ownerId: string;
  excludeIds: (string | null)[];
  mode: 'merge' | 'assign';
  busy: boolean;
  onConfirm: (targetId: string) => void;
  onClose: () => void;
}) {
  const [targetId, setTargetId] = useState('');
  const people = useQuery({
    queryKey: ['smart-people', ownerId, true],
    queryFn: () => api<PersonCluster[]>('/albums/smart/people?include_singletons=true'),
  });
  const targets = people.data?.filter((person) => !excludeIds.includes(person.id)) ?? [];
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{mode === 'merge' ? '合并到其他人物' : '归入已有其他人物'}</DialogTitle>
          <DialogDescription>
            {mode === 'merge' ? '选择保留的人物相册，当前人物的照片将归入其中。' : '选择这张脸所属的人物。'}
          </DialogDescription>
        </DialogHeader>
        {people.isError ? (
          <div role="alert" className="space-y-2 text-sm text-destructive">
            <p>{errorMessage(people.error)}</p>
            <Button variant="outline" size="sm" onClick={() => void people.refetch()}>重新加载人物</Button>
          </div>
        ) : people.isPending ? (
          <p role="status" className="text-sm text-muted-foreground">正在读取人物…</p>
        ) : targets.length === 0 ? (
          <p className="text-sm text-muted-foreground">暂无可选择的其他人物。</p>
        ) : (
          <fieldset disabled={busy} className="max-h-[50vh] space-y-1 overflow-y-auto" aria-label="目标人物">
            {targets.map((person) => (
              <label key={person.id} className="flex cursor-pointer items-center gap-3 rounded-lg p-2 hover:bg-muted has-checked:bg-muted">
                <input type="radio" name="target-person" value={person.id} checked={targetId === person.id}
                  onChange={() => setTargetId(person.id)} />
                <FaceAvatar faceId={person.cover_face_id} className="size-9" />
                <span className="min-w-0 flex-1 truncate">{person.name || '未命名人物'}</span>
                <span className="text-xs text-muted-foreground">{person.image_count} 张</span>
              </label>
            ))}
          </fieldset>
        )}
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={onClose}>取消</Button>
          <Button disabled={busy || people.isError || !targets.some((person) => person.id === targetId)}
            onClick={() => onConfirm(targetId)}>
            {mode === 'merge' ? '确认合并' : '确认归入'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
