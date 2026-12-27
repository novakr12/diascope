import { expect, HOUR, test } from '../support/gallery.js';

const folderRow = (page, name) => page.locator('#folder-tree .folder-row')
  .filter({ has: page.locator('.folder-name', { hasText: name }) });

test('theme is remembered across a reload', async ({ gallery }) => {
  const page = gallery.page;
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await page.locator('#theme-btn').click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
});

test.describe('a photo taken shortly before midnight', () => {
  test.use({
    contents: { fill(library) {
      library.photo('Phone/evening.bmp', { age: 13.5 * HOUR });
    } }
  });

  test('keeps its day and time in a browser of another time zone', async ({ gallery, page }) => {
    await expect(page.locator('.day-label')).toHaveText('Thu, Mar 19');
    await gallery.open('evening.bmp');
    await expect(page.locator('#lb-date')).toHaveText('Thu, Mar 19, 2026 · 23:30');
  });
});

test.describe('a file that is lost while the page loads', () => {
  test.use({ allowedErrors: /ERR_FAILED/ });

  for (const file of ['app.css', 'js/main.js', 'js/toast.js']) {
    test(`is requested again after a second: ${file}`, async ({ gallery, page }) => {
      const loads = [];
      page.on('request', (request) => {
        if (request.isNavigationRequest()) loads.push(Date.now());
      });
      await page.route(`**/${file}`, (route) => (loads.length < 3 ? route.abort() : route.continue()));
      await page.reload({ waitUntil: 'commit' });
      await expect(gallery.tiles.first()).toBeVisible();
      await page.waitForTimeout(1500);
      expect(loads.length).toBe(3);
      expect(loads[2] - loads[1]).toBeGreaterThan(900);
    });
  }
});

test.describe('a photo outside of all folders', () => {
  test.use({
    contents: { fill(library) {
      library.photo('Phone/inside.bmp', { age: HOUR });
      library.photo('outside.bmp', { age: 2 * HOUR });
    } }
  });

  test('is counted even if the folder list arrives first', async ({ gallery, page }) => {
    const folders = page.waitForResponse('**/api/folders');
    await page.route(/\/api\/(status|events)$/, async (route) => {
      await folders;
      await route.continue();
    });
    await page.reload();
    await expect(gallery.tiles).toHaveCount(2);
    await expect(folderRow(page, 'All Media').locator('.folder-count')).toHaveText('2');
  });
});

test.describe('a hostile file name', () => {
  test.skip(process.platform === 'win32');

  const HOSTILE = '<img src=x onerror=window.pwned=1>.bmp';

  test.use({
    contents: { fill(library) {
      library.photo(`Phone/${HOSTILE}`, { age: HOUR });
    } }
  });

  test('is shown as text, never as markup', async ({ gallery, page }) => {
    await expect.poll(() => gallery.names()).toEqual([HOSTILE]);
    await gallery.open(HOSTILE);
    await expect(gallery.shownName).toHaveText(HOSTILE);
    await page.locator('#lb-info').click();
    await expect(page.locator('#lb-panel-body')).toContainText(HOSTILE);
    expect(await page.evaluate(() => window.pwned)).toBeUndefined();
    await expect(page.locator('img[src="x"]')).toHaveCount(0);
  });
});

test.describe('an empty library', () => {
  test.use({ contents: { fill() {} } });

  test('invites a rescan and picks up new media', async ({ gallery, library, page }) => {
    await expect(page.locator('#state-title')).toHaveText('No media yet');
    await expect(page.locator('#state-action')).toHaveText('Rescan library');
    await library.photo('Phone/first.bmp', { age: HOUR });
    await expect(gallery.tile('first.bmp')).toBeVisible();
    await expect(page.locator('#state-panel')).toBeHidden();
  });
});

test.describe('on a phone', () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test('keeps tiles on screen and taps through the navigation', async ({ gallery, page }) => {
    await gallery.settle();
    const boxes = await gallery.tiles.evaluateAll((tiles) => tiles.map((tile) => {
      const box = tile.getBoundingClientRect();
      return { left: box.left, right: box.right };
    }));
    expect(boxes.length).toBeGreaterThan(0);
    for (const { left, right } of boxes) {
      expect(left).toBeGreaterThanOrEqual(0);
      expect(right).toBeLessThanOrEqual(390);
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
    await page.locator('#sidebar-toggle').tap();
    await expect(page.locator('body')).toHaveClass(/nav-open/);
    await folderRow(page, 'Phone').tap();
    await expect(page.locator('body')).not.toHaveClass(/nav-open/);
    await expect(gallery.tiles.first()).toBeVisible();
  });
});

test.describe('on an Android phone', () => {
  const userAgent = 'Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36 Chrome/143.0 Mobile Safari/537.36';
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, userAgent });

  test('offers to open the library in the app', async ({ gallery, page, server }) => {
    await expect(gallery.tiles.first()).toBeVisible();
    const link = page.getByRole('link', { name: 'Open in app' });
    const address = encodeURIComponent(new URL(server.url).origin);
    await expect(link).toHaveAttribute('href', `diascope://open?address=${address}`);
    const [box, search] = [await link.boundingBox(), await page.locator('#search-box').boundingBox()];
    expect(box.x + box.width).toBeLessThanOrEqual(390);
    expect(Math.abs(box.y + box.height / 2 - search.y - search.height / 2)).toBeLessThan(4);
  });
});
