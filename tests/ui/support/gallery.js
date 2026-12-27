import { expect, test as base } from '@playwright/test';
import { Library } from './library.js';
import { Server } from './server.js';

export { expect };
export { DAY, HOUR } from './library.js';

export const test = base.extend({
  contents: [{ fill: (library) => library.fill(60) }, { option: true }],
  allowedErrors: [null, { option: true }],

  library: async ({ contents }, use) => {
    const library = new Library();
    contents.fill(library);
    await use(library);
    library.dispose();
  },

  server: async ({ library }, use) => {
    const server = new Server(library);
    try {
      await server.start();
      await use(server);
    } finally {
      await server.dispose();
    }
  },

  gallery: async ({ page, server, allowedErrors }, use) => {
    const errors = [];
    page.on('pageerror', (error) => errors.push(String(error)));
    page.on('console', (message) => {
      const isExpected = /ERR_NETWORK_CHANGED/.test(message.text()) || allowedErrors?.test(message.text());
      if (message.type() === 'error' && !isExpected) errors.push(message.text());
    });
    const gallery = new Gallery(page);
    await page.goto(server.url);
    await page.waitForSelector('.tile, #state-action:not([hidden])');
    await use(gallery);
    expect(errors, 'errors in the browser console').toEqual([]);
  }
});

export class Gallery {
  constructor(page) {
    this.page = page;
    this.tiles = page.locator('.tile');
    this.lightbox = page.locator('#lightbox');
    this.shownName = page.locator('#lb-name');
    this.counter = page.locator('#lb-counter');
  }

  tile(name) {
    return this.page.getByRole('button', { name: `Photo: ${name}`, exact: true });
  }

  names() {
    return this.tiles.evaluateAll((tiles) => tiles.map((tile) => tile.getAttribute('aria-label').replace(/^\w+: /, '')));
  }

  scrollY() {
    return this.page.evaluate(() => window.scrollY);
  }

  async scrollTo(top) {
    await this.page.evaluate(async (y) => {
      window.scrollTo(0, y);
      for (let frame = 0; frame < 2; frame += 1) await new Promise(requestAnimationFrame);
    }, top);
    await this.settle();
  }

  async scrollDeep(minimum) {
    await expect.poll(async () => {
      await this.scrollTo(minimum);
      return this.scrollY();
    }).toBeGreaterThan(minimum - 2);
  }

  async scrollToPhoto(name) {
    await this.scrollTo(0);
    const step = this.page.viewportSize().height;
    for (let top = 0; await this.tile(name).count() === 0; top += step) await this.scrollDeep(top);
    await this.tile(name).scrollIntoViewIfNeeded();
  }

  async settle() {
    await expect.poll(() => this.page.evaluate(() => {
      const images = [...document.querySelectorAll('.tile-img')];
      return images.length > 0 && images.every((image) => image.classList.contains('is-loaded'));
    })).toBe(true);
  }

  visibleBoxes() {
    return this.tiles.evaluateAll((tiles) => tiles
      .map((tile) => ({ id: tile.dataset.id, box: tile.getBoundingClientRect() }))
      .filter(({ box }) => box.bottom > 110 && box.top < window.innerHeight)
      .map(({ id, box }) => ({ id, left: box.left, top: box.top, width: box.width, height: box.height })));
  }

  async open(name, kind = 'Photo') {
    await this.page.getByRole('button', { name: `${kind}: ${name}`, exact: true }).click();
    await expect(this.lightbox).toHaveClass(/is-visible/);
  }
}

export function expectSameBoxes(actual, expected) {
  expect(actual.map(({ id }) => id)).toEqual(expected.map(({ id }) => id));
  actual.forEach((box, index) => {
    for (const side of ['left', 'top', 'width', 'height']) {
      expect(Math.abs(box[side] - expected[index][side]), `${side} of tile ${index}`).toBeLessThan(1);
    }
  });
}
