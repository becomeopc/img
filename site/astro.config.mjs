import { defineConfig } from 'astro/config';
export default defineConfig({
  site: 'https://becomeopc.github.io',
  base: '/img',
  trailingSlash: 'always',
  output: 'static',
  build: { inlineStylesheets: 'always' },
  devToolbar: { enabled: false },
  markdown: { shikiConfig: { theme: 'github-light' } },
});
