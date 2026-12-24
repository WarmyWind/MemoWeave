import { defineConfig } from 'vite';
import tailwindcss from '@tailwindcss/vite';

const MARKDOWN_PACKAGES = [
  'react-markdown',
  'remark-gfm',
  'remark-',
  'rehype-',
  'mdast-',
  'hast-',
  'micromark',
  'unist-',
  'unified',
  'vfile',
  'property-information',
  'space-separated-tokens',
  'comma-separated-tokens',
  'decode-named-character-reference',
  'character-entities',
  'markdown-table',
  'longest-streak',
  'ccount',
  'devlop',
  'zwitch',
  'bail',
  'trough',
  'trim-lines',
  'is-plain-obj',
  'html-url-attributes',
  'estree-',
];

function normalizeId(id: string): string {
  return id.replace(/\\/g, '/');
}

export default defineConfig({
  plugins: [tailwindcss()],
  build: {
    rollupOptions: {
      output: {
        manualChunks(rawId) {
          const id = normalizeId(rawId);
          if (!id.includes('/node_modules/')) return undefined;
          const afterNm = id.slice(id.lastIndexOf('/node_modules/') + '/node_modules/'.length);
          if (
            afterNm.startsWith('react/') ||
            afterNm.startsWith('react-dom/') ||
            afterNm.startsWith('scheduler/')
          ) {
            return 'vendor-react';
          }
          if (afterNm.startsWith('lucide-react/')) {
            return 'vendor-icons';
          }
          if (afterNm.startsWith('@antv/')) {
            return 'vendor-graph';
          }
          if (afterNm.startsWith('@radix-ui/')) {
            return 'vendor-radix';
          }
          if (MARKDOWN_PACKAGES.some(prefix => afterNm.startsWith(prefix))) {
            return 'vendor-markdown';
          }
          return undefined;
        },
      },
    },
  },
});
