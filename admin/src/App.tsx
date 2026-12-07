import { lazy, Suspense } from 'react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { LoaderCircle } from 'lucide-react';
import { ThemeProvider } from 'next-themes';
import {
  createBrowserRouter,
  createRoutesFromElements,
  Navigate,
  Outlet,
  Route,
  RouterProvider,
} from 'react-router-dom';
import { Toaster } from '@/components/ui/sonner';
import { AuthPage, HomePage } from '@/features/auth/public-pages';

const AppLayout = lazy(() =>
  import('@/components/layout/app-layout').then((m) => ({ default: m.AppLayout })),
);
const AdminOnly = lazy(() =>
  import('@/components/layout/app-layout').then((m) => ({ default: m.AdminOnly })),
);
const GalleryPage = lazy(() =>
  import('@/features/gallery/gallery-page').then((m) => ({ default: m.GalleryPage })),
);
const UploadPage = lazy(() =>
  import('@/features/uploads/upload-page').then((m) => ({ default: m.UploadPage })),
);
const AlbumsPage = lazy(() =>
  import('@/features/albums/albums-page').then((m) => ({ default: m.AlbumsPage })),
);
const TrashPage = lazy(() =>
  import('@/features/trash/trash-page').then((m) => ({ default: m.TrashPage })),
);

const AiStudioPage = lazy(() =>
  import('@/features/ai/ai-studio-page').then((m) => ({
    default: m.AiStudioPage,
  })),
);
const AccountPage = lazy(() =>
  import('@/features/account/account-page').then((m) => ({
    default: m.AccountPage,
  })),
);
const TokensPage = lazy(() => import('@/features/tokens/tokens-page'));
const AdminOverviewPage = lazy(() =>
  import('@/features/admin/overview-page').then((m) => ({
    default: m.AdminOverviewPage,
  })),
);
const ReviewsPage = lazy(() =>
  import('@/features/admin/reviews-page').then((m) => ({
    default: m.ReviewsPage,
  })),
);
const AllImagesPage = lazy(() =>
  import('@/features/admin/all-images-page').then((m) => ({
    default: m.AllImagesPage,
  })),
);
const UsersPage = lazy(() =>
  import('@/features/admin/users-page').then((m) => ({
    default: m.UsersPage,
  })),
);
const AdminSettingsPage = lazy(() =>
  import('@/features/admin/settings-page').then((m) => ({
    default: m.AdminSettingsPage,
  })),
);

function RouteFallback() {
  return (
    <div role="status" className="flex py-20 items-center justify-center text-muted-foreground">
      <LoaderCircle className="size-5 animate-spin text-primary" />
    </div>
  );
}

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      retry: 1,
      refetchOnWindowFocus: false,
    },
  },
});

function RouteErrorBoundary() {
  return (
    <main
      role="alert"
      className="mx-auto flex min-h-dvh max-w-md flex-col items-center justify-center gap-4 px-6 text-center"
    >
      <h1 className="text-lg font-semibold">页面加载失败</h1>
      <p className="text-sm text-muted-foreground">页面文件可能已随版本更新，请刷新后重试。</p>
      <button
        type="button"
        className="rounded-lg bg-primary px-4 py-2 text-primary-foreground"
        onClick={() => window.location.reload()}
      >
        刷新页面
      </button>
    </main>
  );
}

const router = createBrowserRouter(
  createRoutesFromElements(
    <Route
      errorElement={<RouteErrorBoundary />}
      element={
        <Suspense fallback={<RouteFallback />}>
          <Outlet />
        </Suspense>
      }
    >
      <Route path="/" element={<HomePage />} />
      <Route path="/login" element={<AuthPage />} />
      <Route path="/register" element={<AuthPage register />} />
      <Route path="/app" element={<AppLayout />}>
        <Route
          element={
            <Suspense fallback={<RouteFallback />}>
              <Outlet />
            </Suspense>
          }
        >
          <Route index element={<GalleryPage />} />
          <Route path="upload" element={<UploadPage />} />
          <Route path="albums" element={<AlbumsPage />} />
          <Route path="trash" element={<TrashPage />} />
          <Route path="ai" element={<AiStudioPage />} />
          <Route path="account" element={<AccountPage />} />
          <Route path="tokens" element={<TokensPage />} />
          <Route
            path="admin"
            element={
              <AdminOnly>
                <Outlet />
              </AdminOnly>
            }
          >
            <Route index element={<AdminOverviewPage />} />
            <Route path="reviews" element={<ReviewsPage />} />
            <Route path="images" element={<AllImagesPage />} />
            <Route path="users" element={<UsersPage />} />
            <Route path="settings" element={<AdminSettingsPage />} />
          </Route>
        </Route>
      </Route>
      <Route path="*" element={<Navigate to="/" replace />} />
    </Route>,
  ),
);

export function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <ThemeProvider attribute="class" defaultTheme="light" enableSystem disableTransitionOnChange>
        <Toaster position="top-right" />
        <RouterProvider router={router} />
      </ThemeProvider>
    </QueryClientProvider>
  );
}
