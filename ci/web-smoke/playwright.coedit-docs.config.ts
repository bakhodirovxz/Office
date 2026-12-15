import { defineConfig } from '@playwright/test';

// PLAN phase 9 WP6/WP7: Docs co-editing in two and three tabs through a real document server room (coedit-docs.spec.ts for the
// environment). Long: the 5-minute network cut and a server restart run in it.
export default defineConfig({
  testDir: '.',
  testMatch: 'coedit-docs.spec.ts',
  workers: 1,
  retries: 0,
  timeout: 900_000,
  reporter: [['list']],
});
