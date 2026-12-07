import { useEffect, useMemo, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import {
  CloudUpload,
  FolderHeart,
  GalleryVerticalEnd,
  HardDrive,
  Images,
  LayoutDashboard,
  Link2,
  Moon,
  ShieldAlert,
  SlidersHorizontal,
  Sparkles,
  Sun,
  Trash2,
  UserCog,
  KeyRound,
  Users,
} from 'lucide-react';
import { useTheme } from 'next-themes';
import { useNavigate } from 'react-router-dom';
import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
} from '@/components/ui/command';
import { buildAlbumTreeOptions } from '@/lib/albums-tree';
import { api, errorMessage, type Account, type Album, type Page, type Picture } from '@/lib/api';
import { useLayout } from './layout-context';

export function CommandPalette({ account }: { account: Account }) {
  const { commandOpen, setCommandOpen } = useLayout();
  const navigate = useNavigate();
  const { resolvedTheme, setTheme } = useTheme();

  const albums = useQuery({
    queryKey: ['albums'],
    queryFn: () => api<Album[]>('/albums'),
    enabled: commandOpen,
  });

  const albumOptions = useMemo(() => buildAlbumTreeOptions(albums.data), [albums.data]);
  const [input, setInput] = useState('');
  const [keyword, setKeyword] = useState('');
  useEffect(() => {
    if (!commandOpen) {
      setInput('');
      setKeyword('');
      return;
    }
    const timer = window.setTimeout(() => setKeyword(input.trim()), 250);
    return () => window.clearTimeout(timer);
  }, [commandOpen, input]);
  const searchReady = commandOpen && keyword.length >= 1 && keyword === input.trim();
  const results = useQuery({
    queryKey: ['images', 'command', account.user.id, keyword],
    queryFn: ({ signal }) => api<Page<Picture>>(`/images?q=${encodeURIComponent(keyword)}`, 'GET', undefined, signal),
    enabled: searchReady,
  });

  const go = (to: string) => {
    setCommandOpen(false);
    navigate(to);
  };

  return (
    <CommandDialog open={commandOpen} onOpenChange={setCommandOpen}>
      <CommandInput value={input} maxLength={200} onValueChange={setInput} placeholder="搜索图片、人物、地点、AI 标签或相册…" />
      <CommandList>
        <CommandEmpty>{searchReady && results.isPending ? '正在搜索图片…' : '未找到匹配项'}</CommandEmpty>
        {searchReady && results.isError && <p role="alert" className="p-3 text-sm text-destructive">{errorMessage(results.error)}</p>}
        {searchReady && !!results.data?.items.length && (
          <CommandGroup heading="图片、人物与地点匹配">
            <CommandItem value={`all-search-${keyword}`} onSelect={() => go(`/app?q=${encodeURIComponent(keyword)}`)}>
              <Sparkles /><span className="truncate">在图库查看全部「{keyword}」匹配图片</span>
            </CommandItem>
            {results.data.items.slice(0, 8).map((item) => (
              <CommandItem key={item.id} value={`${item.id} ${item.original_name} ${item.location_name || ''} ${keyword}`}
                onSelect={() => go(`/app?lightbox=${encodeURIComponent(item.id)}`)}>
                <Images />
                <span className="truncate">{item.original_name}</span>
                {item.location_name && <span className="ms-auto text-xs text-muted-foreground truncate">{item.location_name}</span>}
              </CommandItem>
            ))}
          </CommandGroup>
        )}

        <CommandGroup heading="我的空间">
          <CommandItem onSelect={() => go('/app')}>
            <Images />
            <span>我的图片库（家庭相册）</span>
          </CommandItem>
          <CommandItem onSelect={() => go('/app?scene=hosting')}>
            <Link2 />
            <span>图床外链库</span>
          </CommandItem>
          <CommandItem onSelect={() => go('/app/upload')}>
            <CloudUpload />
            <span>上传图片工作台</span>
          </CommandItem>
          <CommandItem onSelect={() => go('/app/albums')}>
            <FolderHeart />
            <span>我的相册</span>
          </CommandItem>
          <CommandItem onSelect={() => go('/app/trash')}>
            <Trash2 />
            <span>回收站</span>
          </CommandItem>
          <CommandItem onSelect={() => go('/app/ai')}>
            <Sparkles />
            <span>AI 图片创作台</span>
          </CommandItem>
          <CommandItem onSelect={() => go('/app/account')}>
            <UserCog />
            <span>账号与安全设置</span>
          </CommandItem>
          <CommandItem onSelect={() => go('/app/tokens')}>
            <KeyRound />
            <span>开放 API 与令牌</span>
          </CommandItem>
        </CommandGroup>

        {albumOptions.length > 0 && (
          <>
            <CommandSeparator />
            <CommandGroup heading="快速打开相册">
              {albumOptions.map(({ album, pathLabel }) => (
                <CommandItem
                  key={album.id}
                  value={`${album.id} ${pathLabel}`}
                  onSelect={() => go(`/app?album=${album.id}`)}
                >
                  <FolderHeart />
                  <span className="truncate">{pathLabel}</span>
                </CommandItem>
              ))}
            </CommandGroup>
          </>
        )}

        {account.user.is_admin && (
          <>
            <CommandSeparator />
            <CommandGroup heading="管理控制台">
              <CommandItem onSelect={() => go('/app/admin')}>
                <LayoutDashboard />
                <span>全局概览</span>
              </CommandItem>
              <CommandItem onSelect={() => go('/app/admin/reviews')}>
                <ShieldAlert />
                <span>图片审核</span>
              </CommandItem>
              <CommandItem onSelect={() => go('/app/admin/images')}>
                <GalleryVerticalEnd />
                <span>全部图片</span>
              </CommandItem>
              <CommandItem onSelect={() => go('/app/admin/users')}>
                <Users />
                <span>用户与配额</span>
              </CommandItem>
              <CommandItem onSelect={() => go('/app/admin/settings#settings-site')}>
                <SlidersHorizontal />
                <span>系统设置 · 站点与媒体策略</span>
              </CommandItem>
              <CommandItem
                onSelect={() => go('/app/admin/settings#settings-storage')}
              >
                <HardDrive />
                <span>系统设置 · 存储与数据流转</span>
              </CommandItem>
              <CommandItem onSelect={() => go('/app/admin/settings#settings-ai')}>
                <Sparkles />
                <span>系统设置 · AI 与智能相册</span>
              </CommandItem>
            </CommandGroup>
          </>
        )}

        <CommandSeparator />
        <CommandGroup heading="偏好">
          <CommandItem
            onSelect={() => {
              setTheme(resolvedTheme === 'dark' ? 'light' : 'dark');
              setCommandOpen(false);
            }}
          >
            {resolvedTheme === 'dark' ? <Sun /> : <Moon />}
            <span>
              切换为{resolvedTheme === 'dark' ? '浅色' : '深色'}模式
            </span>
          </CommandItem>
        </CommandGroup>
      </CommandList>
    </CommandDialog>
  );
}
