import { expect, HOUR, test } from '../support/gallery.js';

const ALL = ['beach-1.bmp', 'beach-2.bmp', 'city.bmp', 'chat.bmp', 'map.bmp', 'beach-3.bmp', 'clip-a.mp4', 'clip-b.mp4'];
const PHONE = ['beach-1.bmp', 'beach-2.bmp', 'city.bmp', 'chat.bmp', 'map.bmp'];
const PHOTOS = ['beach-1.bmp', 'beach-2.bmp', 'city.bmp', 'chat.bmp', 'map.bmp', 'beach-3.bmp'];
const VIDEOS = ['clip-a.mp4', 'clip-b.mp4'];
const BEACH = ['beach-1.bmp', 'beach-2.bmp', 'beach-3.bmp'];

const folderRow = (page, name) => page.locator('#folder-tree .folder-row')
  .filter({ has: page.locator('.folder-name', { hasText: name }) });

test.describe('a mixed library', () => {
  test.use({
    contents: { fill(library) {
      library.photo('Phone/Camera/beach-1.bmp', { age: HOUR });
      library.photo('Phone/Camera/beach-2.bmp', { age: 2 * HOUR });
      library.photo('Phone/Camera/city.bmp', { age: 3 * HOUR });
      library.photo('Phone/Screenshots/chat.bmp', { age: 4 * HOUR });
      library.photo('Phone/Screenshots/map.bmp', { age: 5 * HOUR });
      library.photo('Trips/beach-3.bmp', { age: 6 * HOUR });
      library.video('Trips/clip-a.mp4', { age: 7 * HOUR });
      library.video('Trips/clip-b.mp4', { age: 8 * HOUR });
    } }
  });

  test('search narrows the grid', async ({ gallery, page }) => {
    await expect.poll(() => gallery.names()).toEqual(ALL);
    await page.locator('#search-input').fill('beach');
    await expect.poll(() => gallery.names()).toEqual(BEACH);
    await page.locator('#search-clear').click();
    await expect.poll(() => gallery.names()).toEqual(ALL);
  });

  test('empty search offers a way back', async ({ gallery, page }) => {
    await page.locator('#search-input').fill('nothing');
    await expect(page.locator('#state-title')).toHaveText('No matches');
    await expect(page.locator('#state-action')).toHaveText('Clear filters');
    await page.locator('#state-action').click();
    await expect.poll(() => gallery.names()).toEqual(ALL);
    await expect(page.locator('#search-input')).toHaveValue('');
  });

  test('empty search during a scan says so too', async ({ gallery, page }) => {
    const scan = { root: '/photos', version: '1', scanning: true, total_photos: 6, total_videos: 2 };
    await page.route('**/api/status', (route) => route.fulfill({ json: scan }));
    await page.route('**/api/events', (route) => route.fulfill({
      contentType: 'text/event-stream', body: `event: scan\ndata: ${JSON.stringify(scan)}\n\n`
    }));
    await page.reload();
    await expect(gallery.tiles.first()).toBeVisible();
    await expect(page.locator('#rescan-label')).toHaveText('Scanning…');
    await page.locator('#search-input').fill('nothing');
    await expect(page.locator('#state-title')).toHaveText('No matches');
  });

  test('kind buttons filter by type', async ({ gallery, page }) => {
    const videos = page.locator('#kind-filter [data-kind="video"]');
    const photos = page.locator('#kind-filter [data-kind="photo"]');
    const everything = page.locator('#kind-filter [data-kind=""]');
    await videos.click();
    await expect.poll(() => gallery.names()).toEqual(VIDEOS);
    await expect(page.getByRole('button', { name: 'Video: clip-a.mp4', exact: true })).toBeVisible();
    await expect(videos).toHaveAttribute('aria-pressed', 'true');
    await expect(photos).not.toHaveAttribute('aria-pressed', 'true');
    await expect(everything).not.toHaveAttribute('aria-pressed', 'true');
    await photos.click();
    await expect.poll(() => gallery.names()).toEqual(PHOTOS);
    await expect(photos).toHaveAttribute('aria-pressed', 'true');
    await expect(videos).not.toHaveAttribute('aria-pressed', 'true');
    await expect(everything).not.toHaveAttribute('aria-pressed', 'true');
  });

  test('folder rows filter the grid', async ({ gallery, page }) => {
    await folderRow(page, 'Phone').click();
    await expect.poll(() => gallery.names()).toEqual(PHONE);
    await expect(folderRow(page, 'Phone')).toHaveAttribute('aria-current', 'true');
    await folderRow(page, 'Screenshots').click();
    await expect.poll(() => gallery.names()).toEqual(['chat.bmp', 'map.bmp']);
    await folderRow(page, 'All Media').click();
    await expect.poll(() => gallery.names()).toEqual(ALL);
  });

  test('a folder can be clicked while its count changes', async ({ gallery, library, page }) => {
    await folderRow(page, 'Trips').hover();
    await page.mouse.down();
    library.photo('Trips/new.bmp', { age: 0 });
    await expect(folderRow(page, 'Trips').locator('.folder-count')).toHaveText('4');
    await page.mouse.up();
    await expect.poll(() => gallery.names()).toEqual(['new.bmp', 'beach-3.bmp', ...VIDEOS]);
  });

  test('folder toggle only hides the subtree', async ({ gallery, page }) => {
    const toggle = folderRow(page, 'Phone').locator('.folder-toggle');
    await toggle.click();
    await expect(folderRow(page, 'Camera')).toBeHidden();
    await expect.poll(() => gallery.names()).toEqual(ALL);
    await toggle.click();
    await expect(folderRow(page, 'Camera')).toBeVisible();
  });

  test('slash focuses the search field', async ({ gallery, page }) => {
    await expect.poll(() => gallery.names()).toEqual(ALL);
    await page.keyboard.press('/');
    await expect(page.locator('#search-input')).toBeFocused();
  });

  test('folder, kind and search combine', async ({ gallery, page }) => {
    await folderRow(page, 'Trips').click();
    await page.locator('#kind-filter [data-kind="photo"]').click();
    await page.locator('#search-input').fill('beach');
    await expect.poll(() => gallery.names()).toEqual(['beach-3.bmp']);
  });

  test('fast typing keeps only the last result', async ({ gallery, page }) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    let reached;
    const hit = new Promise((resolve) => { reached = resolve; });
    const isBeach = (url) => url.pathname === '/api/media' && url.searchParams.get('q') === 'beach';
    const settled = new Promise((resolve) => {
      for (const event of ['requestfinished', 'requestfailed']) {
        page.on(event, (request) => { if (isBeach(new URL(request.url()))) resolve(); });
      }
    });
    await page.route(isBeach, async (route) => {
      reached();
      await held;
      await route.continue().catch(() => {});
    });
    await page.locator('#search-input').fill('beach');
    await hit;
    await page.locator('#search-input').fill('chat');
    await expect.poll(() => gallery.names()).toEqual(['chat.bmp']);
    release();
    await settled;
    await page.evaluate(() => fetch('/api/status').then((response) => response.json()));
    expect(await gallery.names()).toEqual(['chat.bmp']);
    await gallery.open('chat.bmp');
    await expect(gallery.counter).toHaveText('1 / 1');
  });
});
