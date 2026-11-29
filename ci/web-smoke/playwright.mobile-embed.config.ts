import { defineConfig } from '@playwright/test';

// WP17 mobile embed: the generic DocsAPI host on a phone viewport against a fresh docker run of the document server
// (CONFIG=playwright.mobile-embed.config.ts packaging/docserver/rehearse-generic.sh)
export default defineConfig({ testDir: '.', testMatch: 'mobile-embed.spec.ts', workers: 1, retries: 0, timeout: 240_000, reporter: [['list']] });
