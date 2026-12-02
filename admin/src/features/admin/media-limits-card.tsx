import { useState, type FormEvent } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import {
  api,
  errorMessage,
  limitSize,
  MEDIA_PRESETS,
  mediaLimits,
  MiB,
  type Settings,
} from '@/lib/api';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';

export function MediaLimitsCard({ settings }: { settings: Settings }) {
  const client = useQueryClient();
  const { imageBytes, videoBytes, videoEnabled } = mediaLimits(settings);
  const [image, setImage] = useState(String(imageBytes / MiB));
  const [video, setVideo] = useState(String(videoBytes / MiB));
  const [enabled, setEnabled] = useState(videoEnabled);
  const [busy, setBusy] = useState(false);
  async function save(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    try {
      await api('/settings', 'PATCH', {
        video_upload_enabled: enabled,
        max_image_bytes: Math.round(Number(image) * MiB),
        max_video_bytes: Math.round(Number(video) * MiB),
      });
      await client.invalidateQueries({ queryKey: ['settings'] });
      toast.success('媒体上传限制已保存');
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle>媒体上传与大小限制</CardTitle>
      </CardHeader>
      <CardContent>
        <form className="space-y-4" onSubmit={save}>
          <Label>
            <Switch checked={enabled} onCheckedChange={setEnabled} />
            允许上传视频文件（MP4 / MOV / WebM）
          </Label>
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <Label htmlFor="max-image">单张图片上限（MiB，1–200）</Label>
              <Input
                id="max-image"
                type="number"
                min={1}
                max={200}
                step="any"
                required
                value={image}
                onChange={(e) => setImage(e.target.value)}
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="max-video">单个视频上限（MiB，10–20480）</Label>
              <Input
                id="max-video"
                type="number"
                min={10}
                max={20480}
                step="any"
                required
                value={video}
                onChange={(e) => setVideo(e.target.value)}
              />
            </div>
          </div>
          <div
            role="group"
            aria-label="一键预设"
            className="grid gap-2 sm:grid-cols-2"
          >
            {MEDIA_PRESETS.map((p) => (
              <Button
                type="button"
                variant="outline"
                className="h-auto flex-wrap whitespace-normal"
                key={p.name}
                onClick={() => {
                  setImage(String(p.image));
                  setVideo(String(p.video));
                }}
              >
                {p.name}（{p === MEDIA_PRESETS[1] ? '推荐 · ' : ''}图片{' '}
                {limitSize(p.image * MiB)} / 视频 {limitSize(p.video * MiB)}）
              </Button>
            ))}
          </div>
          <Button disabled={busy} type="submit">
            保存上传限制
          </Button>
          <p className="text-xs text-muted-foreground">
            若宿主机外层使用自建 Nginx 反向代理，建议同步配置{' '}
            <code className="break-words">
              client_max_body_size 0; proxy_request_buffering off;
            </code>
          </p>
        </form>
      </CardContent>
    </Card>
  );
}
