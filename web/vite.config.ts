import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { loadEnv } from "vite";
import { defineConfig } from "vitest/config";

// Ports come from the repository-root .env written by scripts/setup-worktree.sh,
// so parallel worktrees never collide. Only the two port keys are read.
export default defineConfig(({ mode }) => {
  const rootEnv = loadEnv(mode, "..", ["APP_PORT", "WEB_PORT"]);
  const appPort = Number(process.env.APP_PORT ?? rootEnv.APP_PORT ?? 8080);
  const webPort = Number(process.env.WEB_PORT ?? rootEnv.WEB_PORT ?? 5173);
  const backend = `http://127.0.0.1:${appPort}`;

  return {
    plugins: [react(), tailwindcss()],
    server: {
      host: "127.0.0.1",
      port: webPort,
      strictPort: true,
      proxy: {
        "/api": { target: backend, ws: true },
        "/health": backend,
        "/healthz": backend,
      },
    },
    preview: {
      host: "127.0.0.1",
      port: webPort,
      strictPort: true,
    },
    build: {
      outDir: "dist",
      emptyOutDir: true,
    },
    test: {
      environment: "jsdom",
      globals: true,
      setupFiles: ["./src/test/setup.ts"],
      css: false,
    },
  };
});
