import { Eraser, Globe, Layers, Smartphone } from 'lucide-react';
import { CopyCodeRow, SetupGuideDialog } from '@/components/setup-guide';

export default function UploadUsageGuide({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const origin =
    typeof window !== 'undefined'
      ? window.location.origin
      : 'https://你的站点域名';

  return (
    <SetupGuideDialog
      open={open}
      onOpenChange={onOpenChange}
      size="lg"
      title="上传、隐私分享与手机连接 30 秒指南"
      description="快速了解归属空间、公开外链与私密阅后即焚分享、拍摄定位脱敏边界及手机端使用方法。"
    >
      <div className="grid gap-3 sm:grid-cols-2 leading-relaxed">
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-1.5">
          <div className="flex items-center gap-2 font-semibold text-foreground">
            <Layers className="size-4 text-primary shrink-0" />
            <span>1. 归属空间怎么选？</span>
          </div>
          <p className="text-muted-foreground">
            <strong>「图床外链」</strong>适合博客文章、论坛贴图与截图素材；<strong>「家庭相册」</strong>适合个人与家人生活照整理；<strong>「相册+图床」</strong>在两边筛选都能看到。归属空间只管分类展示，不决定谁能打开图片。
          </p>
        </div>

        <div className="rounded-xl border border-border bg-card p-3.5 space-y-1.5">
          <div className="flex items-center gap-2 font-semibold text-foreground">
            <Globe className="size-4 text-primary shrink-0" />
            <span>2. 公开外链 vs 私有分享</span>
          </div>
          <p className="text-muted-foreground">
            发博客或嵌入 Markdown 请设为<strong>「公开访问」</strong>。存私人照片请选<strong>「私有保存」</strong>；想把私有照片临时发给亲友时无需改公开——在图片详情点<strong>「私密分享」</strong>可生成带提取码、限时限次或<strong>「阅后即焚」</strong>的链接（到期或焚毁仅关闭该分享链接，云端原图安全保留）。
          </p>
        </div>

        <div className="rounded-xl border border-border bg-card p-3.5 space-y-1.5">
          <div className="flex items-center gap-2 font-semibold text-foreground">
            <Eraser className="size-4 text-primary shrink-0" />
            <span>3. 清除拍摄定位（EXIF 脱敏）注意</span>
          </div>
          <p className="text-muted-foreground">
            开启后上传<strong>照片</strong>时，服务端会清除 GPS 经纬度与相机信息以保护家庭住址隐私（清除后该照片无法再按 GPS 自动归入「智能相册 → 地点」，仍可手动标注地点）。注意：<strong>视频文件</strong>采用原始字节流式保存，不会擦除视频容器内部原始元数据。
          </p>
        </div>

        <div className="rounded-xl border border-border bg-card p-3.5 space-y-2">
          <div className="flex items-center gap-2 font-semibold text-foreground">
            <Smartphone className="size-4 text-primary shrink-0" />
            <span>4. 手机与 Android 客户端连接</span>
          </div>
          <p className="text-muted-foreground">
            手机浏览器可直接打开本站批量传图；若使用<strong>图湾 Android 原生相册 App</strong>，登录页「站点地址」请填下方根地址（正式版需 <code className="rounded bg-muted px-1">https://</code>，<strong>末尾不要加 <code className="rounded bg-muted px-1">/api</code></strong>）：
          </p>
          <CopyCodeRow value={origin} toastLabel="站点地址已复制" />
        </div>
      </div>
    </SetupGuideDialog>
  );
}
