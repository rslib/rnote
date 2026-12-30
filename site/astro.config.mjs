import { resolve } from 'node:path';
import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import harborTheme from 'starlight-theme-harbor';
import { makePages } from './pages.mjs';

// build.mjs sets these for each version.
const { DOCS_FROM = '../docs', DOCS_VERSION = 'nightly', DOCS_BASE = '/rnote' } = process.env;
const docs = resolve(DOCS_FROM);
const sidebar = makePages(docs);

const followDocs = {
  name: 'follow-docs',
  hooks: {
    'astro:server:setup'({ server }) {
      server.watcher.add(docs);
      server.watcher.on('all', (_, path) => path.startsWith(docs) && makePages(docs));
    },
  },
};

export default defineConfig({
  site: 'https://rslib.github.io',
  base: DOCS_BASE,
  outDir: process.env.DOCS_OUT,
  vite: { server: { fs: { allow: ['.'] } } },
  integrations: [
    followDocs,
    starlight({
      title: 'rnote',
      description: 'A notes app for folders of plain Markdown files, for you and your AI agents.',
      favicon: '/icon.svg',
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/rslib/rnote' }],
      expressiveCode: { shiki: { langAlias: { canvas: 'ts', query: 'txt', highlights: 'txt' } } },
      plugins: [
        harborTheme({
          org: 'rslib',
          version: DOCS_VERSION,
          versionsUrl: '/rnote/versions.json',
          icons: {
            'Get started': 'download',
            'Write and read': 'open-book',
            'Keep text secret': 'padlock',
            'Change how rnote works': 'setting',
            'Work with agents': 'puzzle',
          },
        }),
      ],
      sidebar,
    }),
  ],
});
