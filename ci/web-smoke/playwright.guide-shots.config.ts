import { defineConfig } from '@playwright/test';

// The user guide's screenshots (docs/guide/img) against the real suite-serve binary and the built web dists: see guide-shots.spec.ts.
export default defineConfig({
  testDir: '.',
  testMatch: 'guide-shots.spec.ts',
  workers: 1,
  retries: 0,
  timeout: 240_000,
  reporter: [['list']],
  use: {
    headless: true,
    viewport: { width: 1280, height: 800 },
    // software GL: CI machines have no GPU (same flags as the dist smoke)
    launchOptions: { args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'] },
  },
});
