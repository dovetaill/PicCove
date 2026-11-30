import { fileURLToPath, URL } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [react(), tailwindcss()],
  base: process.env.VITE_BASE_URL || '/',
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          // React also needs Rollup's CommonJS interop during module initialization.
          if (id.includes('commonjsHelpers.js') || /\/node_modules\/(react|react-dom|react-router(?:-dom)?|scheduler)\//.test(id)) return 'vendor-react';
          if (id.includes('/node_modules/@radix-ui/') || id.includes('/node_modules/radix-ui/')) return 'vendor-radix';
          if (id.includes('/node_modules/lucide-react/')) return 'vendor-icons';
        },
      },
    },
  },
  server: {
    host: '127.0.0.1',
    proxy: {
      '/api': 'http://127.0.0.1:3001',
      '/i': 'http://127.0.0.1:3001',
      '/s': 'http://127.0.0.1:3001',
    },
  },
});
