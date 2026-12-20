import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// El instalador no usa SvelteKit: una sola página Svelte montada en #app.
export default defineConfig({
  plugins: [svelte()],
  server: { port: 1421, strictPort: true },
  clearScreen: false
});
