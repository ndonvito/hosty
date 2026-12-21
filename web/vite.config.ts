import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { defineConfig, type Plugin } from 'vite';

/** The binary embeds and serves only compressed files. */
function compress(): Plugin {
  return {
    name: 'compress',
    apply: 'build',
    closeBundle() {
      for (const f of readdirSync('dist', { recursive: true, withFileTypes: true })) {
        if (!f.isFile() || f.name.endsWith('.gz')) continue;
        const p = join(f.parentPath, f.name);
        writeFileSync(p + '.gz', gzipSync(readFileSync(p), { level: 9 }));
        rmSync(p);
      }
    },
  };
}

export default defineConfig({
  plugins: [svelte(), tailwindcss(), compress()],
  build: { modulePreload: { polyfill: false } },
  server: {
    proxy: { '/api': { target: 'https://localhost:8443', secure: false } },
  },
});
