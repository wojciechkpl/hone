// Test-only config; vite.config.ts (the production build) is untouched.
import { defineConfig } from "vitest/config";

export default defineConfig({
  // Make solid-js resolve to its browser (reactive) build, not the SSR one.
  resolve: { conditions: ["browser", "development"] },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
  },
});
