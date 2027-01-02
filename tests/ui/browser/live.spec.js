import { expect, expectSameBoxes, HOUR, test } from '../support/gallery.js';

const COLOR_TOLERANCE = 12;

function centerColor(tile) {
  return tile.locator('img').evaluate((image) => {
    const canvas = document.createElement('canvas');
    canvas.width = 1;
    canvas.height = 1;
    const context = canvas.getContext('2d');
    context.drawImage(image, 0, 0, 1, 1);
    return [...context.getImageData(0, 0, 1, 1).data.slice(0, 3)];
  });
}

test.use({ contents: { fill: (library) => library.fill(900) } });

test('new photos show at the top and reuse the tiles that stay', async ({ gallery, library, page }) => {
  await gallery.settle();
  const kept = await gallery.tile('IMG_00000.bmp').elementHandle();
  library.photo('Phone/new.bmp', { age: -HOUR });
  await expect(gallery.tiles.first()).toHaveAccessibleName('Photo: new.bmp');
  expect(await kept.evaluate((node) => node.isConnected)).toBe(true);
  expect(await gallery.scrollY()).toBe(0);
  await expect(page.locator('#library-stats')).toContainText('901 photos');
});

test('new photos do not move the page for somebody who has scrolled deep', async ({ gallery, library, page }) => {
  await gallery.scrollDeep(16000);
  const before = await gallery.visibleBoxes();
  const scrolled = await gallery.scrollY();
  for (let index = 0; index < 6; index += 1) library.photo(`Phone/new-${index}.bmp`, { age: -HOUR * (index + 1) });
  await expect.poll(() => gallery.scrollY()).toBeGreaterThan(scrolled);
  expectSameBoxes(await gallery.visibleBoxes(), before);
  await expect(page.locator('#library-stats')).toContainText('906 photos');
  await gallery.scrollTo(0);
  await expect(gallery.tiles.first()).toHaveAccessibleName('Photo: new-5.bmp');
});

test.describe('photos of the day that is being backed up', () => {
  test.use({ contents: { fill: (library) => library.fill(400, { spacing: 60 }) } });

  test('stay in place below the new ones', async ({ gallery, library }) => {
    await gallery.scrollDeep(3000);
    const before = await gallery.visibleBoxes();
    const scrolled = await gallery.scrollY();
    library.photo('Phone/new.bmp', { age: -HOUR });
    await expect.poll(() => gallery.scrollY()).toBeGreaterThan(scrolled);
    expectSameBoxes(await gallery.visibleBoxes(), before);
  });

  test('leave no gaps when they arrive between the old ones', async ({ gallery, library, page }) => {
    await gallery.scrollToPhoto('IMG_00200.bmp');
    const added = [195, 200, 210];
    for (const index of added) library.photo(`Phone/new-${index}.bmp`, { age: index * 60 + 30 });
    for (const index of added) await expect(gallery.tile(`new-${index}.bmp`)).toHaveCount(1);
    const gaps = await page.locator('#grid').evaluate((grid) => {
      const rowEnds = new Map();
      for (const tile of grid.querySelectorAll('.tile')) rowEnds.set(tile.offsetTop, tile.offsetLeft + tile.offsetWidth);
      return [...rowEnds.values()].map((end) => grid.clientWidth - end);
    });
    expect(gaps.length).toBeGreaterThan(10);
    expect(Math.max(...gaps)).toBeLessThan(2);
  });
});

test('hidden tabs leave room for more tabs and catch up when they are shown', async ({ context, gallery, library, page, server }) => {
  const setHidden = (tab, hidden) => tab.evaluate((value) => {
    Object.defineProperty(document, 'hidden', { configurable: true, value });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
  const openTab = async () => {
    const tab = await context.newPage();
    await tab.goto(server.url);
    await expect(tab.locator('.tile').first()).toBeVisible();
    return tab;
  };
  await setHidden(page, true);
  for (let count = 0; count < 5; count += 1) await setHidden(await openTab(), true);
  const seventh = await openTab();
  library.photo('Phone/while-hidden.bmp', { age: -HOUR });
  await expect(seventh.locator('.tile').first()).toHaveAccessibleName('Photo: while-hidden.bmp');
  await expect(gallery.tile('while-hidden.bmp')).toHaveCount(0);
  await setHidden(page, false);
  await expect(gallery.tiles.first()).toHaveAccessibleName('Photo: while-hidden.bmp');
});

test('a deleted photo leaves and an edited photo gets its new picture', async ({ gallery, library }) => {
  await gallery.settle();
  library.remove('Phone/IMG_00001.bmp');
  library.photo('Phone/IMG_00002.bmp', { age: HOUR - 60, width: 24, height: 32, color: [10, 230, 60] });
  library.photo('Phone/IMG_00003.bmp', { age: 1.5 * HOUR, width: 32, height: 32, color: [10, 230, 60] });
  await expect(gallery.tile('IMG_00001.bmp')).toHaveCount(0);
  for (const name of ['IMG_00002.bmp', 'IMG_00003.bmp']) {
    await expect.poll(async () => {
      const color = await centerColor(gallery.tile(name));
      return Math.max(...color.map((value, index) => Math.abs(value - [10, 230, 60][index])));
    }).toBeLessThan(COLOR_TOLERANCE);
  }
});

test('the focus moves to the next photo when the focused one is deleted', async ({ gallery, library }) => {
  await gallery.settle();
  await gallery.tile('IMG_00005.bmp').focus();
  library.remove('Phone/IMG_00005.bmp');
  await expect(gallery.tile('IMG_00006.bmp')).toBeFocused();
});

test('the focused folder keeps the focus while its counts change', async ({ gallery, library, page }) => {
  await gallery.settle();
  const folder = page.locator('.folder-row', { hasText: 'Phone' });
  await folder.focus();
  library.photo('Phone/new.bmp', { age: -HOUR });
  await expect(folder).toContainText('901');
  await expect(folder).toBeFocused();
});

test('the open photo stays open while the grid changes under it', async ({ gallery, library, page }) => {
  await gallery.open('IMG_00004.bmp');
  await expect(gallery.counter).toHaveText('5 / 120+');
  library.photo('Phone/new.bmp', { age: -HOUR });
  await expect(gallery.counter).toHaveText('6 / 121+');
  await expect(gallery.shownName).toHaveText('IMG_00004.bmp');
  await page.keyboard.press('ArrowRight');
  await expect(gallery.shownName).toHaveText('IMG_00005.bmp');
  await page.keyboard.press('ArrowLeft');
  await page.keyboard.press('ArrowLeft');
  await expect(gallery.shownName).toHaveText('IMG_00003.bmp');
  library.remove('Phone/IMG_00003.bmp');
  await expect(gallery.lightbox).toBeHidden();
});

test('a refresh stops as soon as it has found the change', async ({ gallery, library, page }) => {
  await expect.poll(async () => {
    await gallery.scrollTo(1e6);
    return gallery.tile('IMG_00899.bmp').count();
  }).toBe(1);
  let pages = 0;
  page.on('request', (request) => {
    if (request.url().includes('/api/media?')) pages += 1;
  });
  library.photo('Phone/new.bmp', { age: -HOUR });
  await expect(page.locator('#library-stats')).toContainText('901 photos');
  await gallery.scrollTo(0);
  await expect(gallery.tiles.first()).toHaveAccessibleName('Photo: new.bmp');
  expect(pages).toBe(1);
  library.remove('Phone/IMG_00600.bmp');
  await expect.poll(() => pages).toBe(3);
  await gallery.scrollToPhoto('IMG_00601.bmp');
  await expect(gallery.tile('IMG_00600.bmp')).toHaveCount(0);
});

test.describe('while a library is being indexed', () => {
  test.use({ contents: { fill: (library) => library.fill(20, { spacing: 200 * HOUR }) } });

  test('a flood of new photos is not loaded completely by somebody at the top', async ({ gallery, library, page }) => {
    await gallery.settle();
    const deeperPages = [];
    page.on('request', (request) => {
      if (request.url().includes('before_id=')) deeperPages.push(request.url());
    });
    library.fill(1500, { folder: 'Backup', spacing: 60 });
    await expect(page.locator('#library-stats')).toContainText('1,520 photos');
    await expect(page.locator('.day-count').first()).toHaveText('120+');
    expect(deeperPages).toEqual([]);
  });
});

test('a burst of updates is merged into few requests', async ({ gallery, library, page }) => {
  await gallery.settle();
  const started = Date.now();
  let refreshes = 0;
  let inFlight = 0;
  let mostInFlight = 0;
  const isMedia = (request) => request.url().includes('/api/media?');
  page.on('request', (request) => {
    if (!isMedia(request)) return;
    refreshes += 1;
    inFlight += 1;
    mostInFlight = Math.max(mostInFlight, inFlight);
  });
  page.on('requestfinished', (request) => { if (isMedia(request)) inFlight -= 1; });
  for (let index = 0; index < 12; index += 1) {
    library.photo(`Phone/new-${index}.bmp`, { age: -HOUR * (index + 1) });
    await page.evaluate(() => new Promise((done) => { setTimeout(done, 100); }));
  }
  await expect(gallery.tiles.first()).toHaveAccessibleName('Photo: new-11.bmp');
  await expect(page.locator('#library-stats')).toContainText('912 photos');
  expect(mostInFlight).toBe(1);
  expect(refreshes).toBeLessThanOrEqual(2 + (Date.now() - started) / 2000);
});

test.describe('when the server goes away', () => {
  test.use({ allowedErrors: /ERR_CONNECTION_REFUSED|ERR_EMPTY_RESPONSE|ERR_INCOMPLETE_CHUNKED_ENCODING|ERR_CONNECTION_RESET/ });

  test('the page catches up by itself after a restart', async ({ gallery, library, page, server }) => {
    await gallery.settle();
    await server.stop();
    library.photo('Phone/while-away.bmp', { age: -HOUR });
    await page.locator('[data-kind=video]').click();
    await expect(page.locator('#toast')).toHaveText('Could not load media');
    await expect(gallery.tiles.first()).toBeVisible();
    await page.locator('[data-kind=""]').click();
    await server.start();
    await expect(gallery.tiles.first()).toHaveAccessibleName('Photo: while-away.bmp');
    await gallery.settle();
  });
});
