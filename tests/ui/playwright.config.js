import { defineConfig } from '@playwright/test';

export default defineConfig({
  testDir: 'browser',
  fullyParallel: true,
  workers: 4,
  forbidOnly: !!process.env.CI,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
  use: {
    browserName: 'chromium',
    viewport: { width: 1280, height: 820 },
    locale: 'en-US',
    timezoneId: 'Asia/Tokyo',
    colorScheme: 'dark',
    trace: 'retain-on-failure'
  }
});
