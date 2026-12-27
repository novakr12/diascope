import { DAY, expect, test } from '../support/gallery.js';

function stageCenter(page) {
  const { width, height } = page.viewportSize();
  return { x: width / 2, y: height / 2 };
}

function panOf(page) {
  return page.locator('#lb-img').evaluate((image) => {
    const { m41, m42, a } = new DOMMatrix(getComputedStyle(image).transform);
    return { x: m41, y: m42, scale: a };
  });
}

test('opens from a tile, pages with the arrow keys and gives the focus back', async ({ gallery, page }) => {
  await gallery.open('IMG_00002.bmp');
  await expect(gallery.shownName).toHaveText('IMG_00002.bmp');
  await expect(gallery.counter).toHaveText('3 / 60');
  await expect(gallery.lightbox).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(page.locator('.tile:focus')).toHaveCount(0);
  await page.keyboard.press('ArrowRight');
  await expect(gallery.shownName).toHaveText('IMG_00003.bmp');
  await page.keyboard.press('ArrowLeft');
  await page.keyboard.press('ArrowLeft');
  await expect(gallery.counter).toHaveText('2 / 60');
  await page.keyboard.press('Escape');
  await expect(gallery.lightbox).toBeHidden();
  await expect(gallery.tile('IMG_00002.bmp')).toBeFocused();
});

test('zooms out of the tile and back into it', async ({ gallery, page }) => {
  await gallery.settle();
  const tile = await gallery.tile('IMG_00001.bmp').boundingBox();
  const samples = await page.evaluate(async () => {
    const stage = document.getElementById('lb-stage');
    const seen = [];
    const watch = new MutationObserver(() => seen.push({ style: stage.style.transform, classes: stage.className }));
    watch.observe(stage, { attributes: true });
    document.querySelectorAll('.tile')[1].click();
    await new Promise((done) => { document.getElementById('lightbox').addEventListener('transitionend', done, { once: true }); });
    document.getElementById('lb-close').click();
    return seen;
  });
  const [, x, y] = samples[0].style.match(/translate3d\((-?[\d.]+)px, (-?[\d.]+)px/).map(Number);
  const center = stageCenter(page);
  expect(Math.abs(center.x + x - (tile.x + tile.width / 2))).toBeLessThan(2);
  expect(Math.abs(center.y + y - (tile.y + tile.height / 2))).toBeLessThan(2);
  await expect(gallery.lightbox).toBeHidden();
  await expect(page.locator('#lb-stage')).toHaveAttribute('style', '');
});

test.describe('a library of more than one page', () => {
  test.use({ contents: { fill: (library) => library.fill(130) } });

  test('stops at the first photo and loads more until the last one', async ({ gallery, page }) => {
    await gallery.open('IMG_00000.bmp');
    await expect(page.locator('#lb-prev')).toBeDisabled();
    await expect(gallery.counter).toHaveText('1 / 120+');
    for (let position = 1; position < 130; position += 1) {
      await expect(gallery.counter).toContainText(`${position} / `);
      await page.keyboard.press('ArrowRight');
    }
    await expect(gallery.counter).toHaveText('130 / 130');
    await expect(page.locator('#lb-next')).toBeDisabled();
  });

  test('closes from a photo whose tile is not in the page and keeps the scroll position', async ({ gallery, page }) => {
    await gallery.open('IMG_00001.bmp');
    for (let step = 1; step < 110; step += 1) {
      await expect(gallery.counter).toContainText(`${step + 1} / `);
      await page.keyboard.press('ArrowRight');
    }
    await expect(gallery.tile('IMG_00110.bmp')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(gallery.lightbox).toBeHidden();
    expect(await gallery.scrollY()).toBe(0);
    await expect(gallery.tile('IMG_00001.bmp')).toBeFocused();
  });
});

test.describe('while the next page cannot be loaded', () => {
  test.use({ contents: { fill: (library) => library.fill(130) }, allowedErrors: /ERR_FAILED/ });

  test('asks once, not all the time, and goes on afterwards', async ({ gallery, page }) => {
    let requests = 0;
    await page.route('**/api/media?*before_id=*', (route) => {
      requests += 1;
      return route.abort();
    });
    await gallery.scrollToPhoto('IMG_00117.bmp');
    requests = 0;
    await gallery.open('IMG_00117.bmp');
    await page.waitForTimeout(1000);
    expect(requests).toBeLessThan(10);
    await page.unrouteAll();
    await page.keyboard.press('ArrowRight');
    await expect(gallery.counter).toHaveText('119 / 130');
  });
});

test('keeps only the current photo and its direct neighbours loaded', async ({ gallery, page }) => {
  await page.evaluate(() => {
    const Original = window.Image;
    window.preloads = [];
    window.Image = function Image() {
      const image = new Original();
      window.preloads.push(image);
      return image;
    };
  });
  await gallery.open('IMG_00010.bmp');
  for (let step = 0; step < 12; step += 1) await page.keyboard.press('ArrowRight');
  await expect(gallery.shownName).toHaveText('IMG_00022.bmp');
  expect(await page.evaluate(() => window.preloads.filter((image) => image.hasAttribute('src')).length)).toBe(2);
  await page.keyboard.press('Escape');
  expect(await page.evaluate(() => window.preloads.filter((image) => image.hasAttribute('src')).length)).toBe(0);
});

test('keeps the preview when the browser cannot show the original', async ({ gallery, page }) => {
  let requests = 0;
  await page.route('**/api/original/**', (route) => {
    requests += 1;
    return route.fulfill({ contentType: 'image/heic', body: 'not for browsers' });
  });
  await gallery.open('IMG_00000.bmp');
  const image = page.locator('#lb-img');
  for (let turn = 0; turn < 2; turn += 1) {
    await page.keyboard.press('z');
    await expect(gallery.counter).toHaveText('1 / 60 · 250%');
    await expect.poll(() => requests).toBe(1);
    await expect(image).toHaveAttribute('src', /size=lg/);
    await expect.poll(() => image.evaluate((node) => node.naturalWidth)).toBeGreaterThan(0);
    await page.keyboard.press('0');
  }
  await expect(page.getByText('Could not load photo')).toBeHidden();
});

test('zooms with wheel, keys and double click between fit and 6x', async ({ gallery, page }) => {
  await gallery.open('IMG_00000.bmp');
  const { x, y } = stageCenter(page);
  await page.mouse.move(x, y);
  for (let turn = 0; turn < 20; turn += 1) await page.mouse.wheel(0, -180);
  await expect(gallery.counter).toHaveText('1 / 60 · 600%');
  await expect(page.locator('#lb-img')).toHaveAttribute('src', /\/api\/original\//);
  for (let turn = 0; turn < 20; turn += 1) await page.mouse.wheel(0, 180);
  await expect(gallery.counter).toHaveText('1 / 60');
  await page.keyboard.press('z');
  await expect(gallery.counter).toHaveText('1 / 60 · 250%');
  await page.keyboard.press('0');
  await expect(gallery.counter).toHaveText('1 / 60');
  await page.locator('#lb-img').dblclick();
  await expect(gallery.counter).toHaveText('1 / 60 · 250%');
  await page.keyboard.press('ArrowRight');
  await expect(gallery.counter).toHaveText('2 / 60');
});

test.describe('photos larger than the window', () => {
  test.use({
    contents: {
      fill(library) {
        library.photo('Phone/large.bmp', { width: 1600, height: 1200 });
        library.photo('Phone/tall.bmp', { width: 1200, height: 1600, age: DAY });
      }
    }
  });

  test('fit into the window with their own proportions', async ({ gallery, page }) => {
    for (const [name, aspect] of [['large.bmp', 4 / 3], ['tall.bmp', 3 / 4]]) {
      await gallery.open(name);
      await expect.poll(async () => (await page.locator('#lb-img').boundingBox()).height).toBeCloseTo(820, 0);
      const image = await page.locator('#lb-img').boundingBox();
      expect(image.width / image.height).toBeCloseTo(aspect, 2);
      expect(Math.abs(image.y)).toBeLessThan(1);
      expect(Math.abs(image.x + image.width / 2 - 640)).toBeLessThan(1);
      await page.keyboard.press('Escape');
      await expect(gallery.lightbox).toBeHidden();
    }
  });

  test('cannot be dragged off the screen, and dragging does not close them', async ({ gallery, page }) => {
    await gallery.open('large.bmp');
    await expect.poll(async () => (await page.locator('#lb-img').boundingBox()).height).toBeCloseTo(820, 0);
    await page.keyboard.press('z');
    await expect.poll(async () => (await panOf(page)).scale).toBeCloseTo(2.5, 2);
    const { x, y } = stageCenter(page);
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 20, y + 20, { steps: 2 });
    await page.mouse.move(x + 5000, y + 5000, { steps: 4 });
    await page.mouse.up();
    const image = await page.locator('#lb-img').boundingBox();
    expect(Math.abs(image.x)).toBeLessThan(2);
    expect(Math.abs(image.y)).toBeLessThan(2);
    await expect(gallery.lightbox).toHaveClass(/is-visible/);
    await page.keyboard.press('0');
    await expect.poll(async () => (await panOf(page)).x).toBe(0);
  });
});

test.describe('a very long screenshot', () => {
  test.use({ contents: { fill: (library) => library.photo('Phone/chat.bmp', { width: 300, height: 9000 }) } });

  test('can be zoomed until its text is readable', async ({ gallery, page }) => {
    await gallery.open('chat.bmp');
    const { x, y } = stageCenter(page);
    await page.mouse.move(x, y);
    for (let turn = 0; turn < 20; turn += 1) await page.mouse.wheel(0, -180);
    const width = async () => (await page.locator('#lb-img').boundingBox()).width;
    await expect.poll(width).toBeGreaterThanOrEqual(600);
    expect(await width()).toBeLessThan(620);
  });
});

test.describe('a large photo in a large window', () => {
  test.use({
    viewport: { width: 2560, height: 1440 },
    contents: { fill: (library) => library.photo('Phone/large.bmp', { width: 2400, height: 1800 }) }
  });

  test('fills it although its preview is smaller', async ({ gallery, page }) => {
    await gallery.open('large.bmp');
    const box = () => page.locator('#lb-img').boundingBox();
    await expect.poll(async () => (await box()).height).toBeCloseTo(1440, 0);
    expect((await box()).width).toBeCloseTo(1920, 0);
    await page.setViewportSize({ width: 1200, height: 1440 });
    await expect.poll(async () => (await box()).width).toBeCloseTo(1200, 0);
    expect((await box()).height).toBeCloseTo(900, 0);
  });
});

test.describe('videos', () => {
  test.use({
    allowedErrors: /./,
    contents: {
      fill(library) {
        library.sound('Clips/works.webm');
        library.video('Clips/broken.mp4', { age: DAY });
      }
    }
  });

  test('play, pause and mute with the keyboard', async ({ gallery, page }) => {
    await gallery.open('works.webm', 'Video');
    const video = page.locator('#lb-video');
    const isPaused = () => video.evaluate((node) => node.paused);
    await expect.poll(() => video.evaluate((node) => node.readyState)).toBeGreaterThan(0);
    const before = await isPaused();
    await page.keyboard.press(' ');
    await expect.poll(isPaused).toBe(!before);
    await page.keyboard.press(' ');
    await expect.poll(isPaused).toBe(before);
    await page.keyboard.press('m');
    expect(await video.evaluate((node) => node.muted)).toBe(true);
    await expect(gallery.lightbox).toBeVisible();
    await page.locator('#lb-close').focus();
    await page.keyboard.press(' ');
    await expect(gallery.lightbox).toBeHidden();
  });

  test('that cannot be played say so', async ({ gallery, page }) => {
    await gallery.open('broken.mp4', 'Video');
    await expect(page.getByText('This video cannot be played here')).toBeVisible();
  });
});

test.describe('on a phone', () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  async function swipe(page, from, to) {
    const session = await page.context().newCDPSession(page);
    const at = (x) => [{ x, y: 400 }];
    await session.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: at(from) });
    await session.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: at((from + to) / 2) });
    await session.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: at(to) });
    await session.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  }

  test('a swipe shows the next and the previous photo', async ({ gallery, page }) => {
    await gallery.open('IMG_00001.bmp');
    await swipe(page, 320, 80);
    await expect(gallery.shownName).toHaveText('IMG_00002.bmp');
    await swipe(page, 80, 320);
    await expect(gallery.shownName).toHaveText('IMG_00001.bmp');
    await swipe(page, 200, 180);
    await expect(gallery.shownName).toHaveText('IMG_00001.bmp');
  });
});
