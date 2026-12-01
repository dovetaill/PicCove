import {
  type LucideIcon,
  CloudUpload,
  FolderHeart,
  GalleryVerticalEnd,
  Images,
  LayoutDashboard,
  Link2,
  ShieldAlert,
  SlidersHorizontal,
  Sparkles,
  Trash2,
  UserCog,
  Users,
} from 'lucide-react';
export type MenuItem = {
  heading?: string;
  title?: string;
  path?: string;
  icon?: LucideIcon;
  badge?: string;
};
export type MenuConfig = MenuItem[];

export function buildSidebarMenu(
  isAdmin: boolean,
  pendingReviews?: number,
): MenuConfig {
  const menu: MenuConfig = [
    { heading: '家庭相册' },
    {
      title: '图片库',
      path: '/app',
      icon: Images,
    },
    {
      title: '相册',
      path: '/app/albums',
      icon: FolderHeart,
    },
    {
      title: '回收站',
      path: '/app/trash',
      icon: Trash2,
    },
    { heading: '图床与创作' },
    {
      title: '上传图片',
      path: '/app/upload',
      icon: CloudUpload,
    },
    {
      title: '图床外链库',
      path: '/app?scene=hosting',
      icon: Link2,
    },
    {
      title: 'AI 创作台',
      path: '/app/ai',
      icon: Sparkles,
    },
    { heading: '个人中心' },
    {
      title: '账号与安全',
      path: '/app/account',
      icon: UserCog,
    },
  ];

  if (isAdmin) {
    menu.push(
      { heading: '管理控制台' },
      {
        title: '全局概览',
        path: '/app/admin',
        icon: LayoutDashboard,
      },
      {
        title: '图片审核',
        path: '/app/admin/reviews',
        icon: ShieldAlert,
        badge:
          pendingReviews && pendingReviews > 0
            ? String(pendingReviews)
            : undefined,
      },
      {
        title: '全部图片',
        path: '/app/admin/images',
        icon: GalleryVerticalEnd,
      },
      {
        title: '用户与配额',
        path: '/app/admin/users',
        icon: Users,
      },
      {
        title: '系统设置',
        path: '/app/admin/settings',
        icon: SlidersHorizontal,
      },
    );
  }

  return menu;
}
