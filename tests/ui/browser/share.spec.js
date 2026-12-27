import { expect, test as base } from '@playwright/test';
import { Library } from '../support/library.js';
import { Server } from '../support/server.js';

const test = base.extend({
  link: async ({}, use) => {
    const library = new Library();
    library.fill(3);
    const server = new Server(library);
    try {
      await server.start(['--share', '--share-port', '0']);
      await use(server.shareLink.replace('127.0.0.1', 'photo-pc.lan'));
    } finally {
      await server.dispose();
      library.dispose();
    }
  }
});

test.use({
  ignoreHTTPSErrors: true,
  launchOptions: { args: ['--host-resolver-rules=MAP photo-pc.lan 127.0.0.1'] }
});

for (const [button, scheme] of [['Open in this browser', 'https:'], ['Open without encryption', 'http:']]) {
  test(`the shared link opens the library over ${scheme}`, async ({ context, link, page }) => {
    const { host, hash } = new URL(link);
    const token = new URLSearchParams(hash.slice(1)).get('token');
    const sent = [];
    page.on('request', (request) => sent.push(request.url()));
    await page.goto(link);
    await expect(page.getByText('This link has no valid key')).toBeHidden();
    await expect(page.getByRole('link', { name: 'Open in the Diascope app' })).toBeHidden();
    expect(sent.join()).not.toContain('token=');
    await page.getByRole('link', { name: button }).click();
    await expect(page.locator('.tile')).toHaveCount(3);
    expect(page.url()).toBe(`${scheme}//${host}/`);
    const [cookie] = await context.cookies(page.url());
    expect(cookie).toMatchObject({ value: token, httpOnly: true, secure: scheme === 'https:' });
    await page.reload();
    await expect(page.locator('.tile')).toHaveCount(3);
    if (scheme === 'https:') {
      const plain = await page.goto(`http://${host}/`);
      expect(plain.status()).toBe(401);
      expect((await plain.request().allHeaders()).cookie ?? '').not.toContain(token);
    }
  });
}

test('a link without a proper key only explains itself', async ({ link, page }) => {
  const { origin } = new URL(link);
  for (const hash of ['', '#token=short', '#token="><img src=x onerror=alert(1)>&cert=x']) {
    await page.goto('about:blank');
    await page.goto(`${origin}/open${hash}`);
    await expect(page.getByText('This link has no valid key')).toBeVisible();
    await expect(page.locator('a:visible')).toHaveCount(0);
  }
});

test.describe('on an Android phone', () => {
  test.use({ userAgent: 'Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36 Chrome/143.0 Mobile Safari/537.36' });

  test('the app gets the key and the certificate', async ({ link, page }) => {
    const { hash, origin } = new URL(link);
    const key = new URLSearchParams(hash.slice(1));
    await page.goto(link);
    const app = page.getByRole('link', { name: 'Open in the Diascope app' });
    const { searchParams } = new URL(await app.getAttribute('href'));
    expect(Object.fromEntries(searchParams)).toEqual({
      address: origin, token: key.get('token'), cert: key.get('cert')
    });
  });
});
