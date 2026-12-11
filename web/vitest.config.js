import { defineConfig } from "vitest/config";

// Separate from vite.config.js on purpose: that file's default export is a config
// *factory* (`makeBuildConfig(tool, emptyOutDir)`) used by the per-tool build configs,
// not a resolved Vite config — Vitest would choke on it if it tried to auto-load it.
// Vitest prefers vitest.config.* over vite.config.* when both exist, so this is picked
// up automatically and the app's build configs are left untouched.
export default defineConfig({
  // Debug logging off, as in a build (vite.config.js defines it there).
  define: { __DEBUG__: "false" },
  test: {
    environment: "node",
    include: ["src/**/*.test.js"],
  },
});
