import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// El instalador no usa SvelteKit: una sola página Svelte montada en #app.
export default defineConfig({
  plugins: [svelte()],
  // Rutas relativas: permite abrir dist/index.html directo para verificar el layout.
  base: './',
  server: { port: 1421, strictPort: true },
  clearScreen: false
});
