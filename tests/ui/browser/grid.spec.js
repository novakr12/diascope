import { DAY, expect, HOUR, test } from '../support/gallery.js';

test.describe('a few photos', () => {
  test.use({
    contents: { fill(library) {
      library.photo('Phone/newest.bmp', { age: 0 });
      library.photo('Phone/same-day.bmp', { age: 2 * HOUR });
      library.photo('Phone/yesterday.bmp', { age: DAY });
      library.photo('Camera/last-month.bmp', { age: 30 * DAY });
    } }
  });

  test('are grouped by day and month, newest first', async ({ gallery, page }) => {
    expect(await gallery.names()).toEqual(['newest.bmp', 'same-day.bmp', 'yesterday.bmp', 'last-month.bmp']);
    await expect(page.locator('.month-title')).toHaveText(['March 2026', 'February 2026']);
    await expect(page.locator('.day-label')).toHaveText(['Fri, Mar 20', 'Thu, Mar 19', 'Wed, Feb 18']);
    await expect(page.locator('.day-count')).toHaveText(['2', '1', '1']);
    await gallery.settle();
  });
});

test.describe('thousands of photos', () => {
  test.use({ contents: { fill: (library) => library.fill(3000) } });

  test('keep the number of tiles in the page bounded', async ({ gallery, page }) => {
    await gallery.settle();
    const height = page.viewportSize().height;
    let most = 0;
    for (let screen = 0; screen < 60; screen += 1) {
      await page.mouse.wheel(0, height);
      await page.evaluate(() => new Promise(requestAnimationFrame));
      most = Math.max(most, await gallery.tiles.count());
    }
    expect(await gallery.scrollY()).toBeGreaterThan(20 * height);
    expect(most).toBeLessThan(200);
    expect(await page.locator('.day').count()).toBeLessThan(20);
    await gallery.settle();
    expect(await gallery.tiles.count()).toBeGreaterThan(10);
  });

  test('stay where they are when rows leave and come back', async ({ gallery, page }) => {
    await gallery.scrollDeep(6000);
    const before = await gallery.visibleBoxes();
    const height = await page.evaluate(() => document.documentElement.scrollHeight);
    await gallery.scrollDeep(14000);
    await gallery.scrollTo(6000);
    expect(await gallery.visibleBoxes()).toEqual(before);
    expect(await page.evaluate(() => document.documentElement.scrollHeight)).toBeGreaterThanOrEqual(height);
  });

  test('keep the photo at the top in place when the window is resized', async ({ gallery, page }) => {
    await gallery.scrollDeep(8000);
    const [first] = await gallery.visibleBoxes();
    await page.setViewportSize({ width: 1000, height: 820 });
    const top = () => page.evaluate(
      (id) => document.querySelector(`[data-id="${id}"]`)?.getBoundingClientRect().top, first.id
    );
    await expect.poll(async () => (await gallery.visibleBoxes())[0].width).not.toBe(first.width);
    expect(Math.abs(await top() - first.top)).toBeLessThan(first.height);
    const { id } = (await gallery.visibleBoxes())[0];
    expect(id).toBe(first.id);
  });

  test('do not load thumbnails for everything that flies past', async ({ gallery, page }) => {
    await gallery.scrollDeep(30000);
    await gallery.scrollTo(0);
    const requested = [];
    page.on('request', (request) => {
      if (request.url().includes('/api/thumb/')) requested.push(request.url());
    });
    const slowFrames = await page.evaluate(async () => {
      let slow = 0;
      for (let top = 0; top <= 28000; top += 1000) {
        const started = performance.now();
        window.scrollTo(0, top);
        await new Promise(requestAnimationFrame);
        if (performance.now() - started > 60) slow += 1;
      }
      return slow;
    });
    await gallery.settle();
    expect(requested.length).toBeLessThan(120 + slowFrames * 150);
  });

  test('keep the keyboard focus while its tile is far off screen', async ({ gallery, page }) => {
    await gallery.settle();
    await gallery.tile('IMG_00003.bmp').focus();
    await gallery.scrollDeep(12000);
    await expect(gallery.tile('IMG_00003.bmp')).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(gallery.tile('IMG_00004.bmp')).toBeFocused();
    await expect(gallery.tile('IMG_00004.bmp')).toBeInViewport();
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Shift+Tab');
    await expect(gallery.tile('IMG_00002.bmp')).toBeFocused();
  });

  test('are reachable with the Tab key past the loaded rows', async ({ gallery, page }) => {
    await gallery.settle();
    await gallery.tile('IMG_00000.bmp').focus();
    for (let step = 0; step < 150; step += 1) await page.keyboard.press('Tab');
    await expect(gallery.tile('IMG_00150.bmp')).toBeFocused();
    await expect(gallery.tile('IMG_00150.bmp')).toBeInViewport();
  });
});
