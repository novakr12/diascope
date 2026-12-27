import { mkdirSync, mkdtempSync, renameSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';

const HEADER_BYTES = 54;
const NEWEST = Date.UTC(2026, 2, 20, 12) / 1000;
export const HOUR = 3600;
export const DAY = 24 * HOUR;

function bmp(width, height, [red, green, blue]) {
  const stride = Math.ceil((width * 3) / 4) * 4;
  const file = Buffer.alloc(HEADER_BYTES + stride * height);
  file.write('BM');
  file.writeUInt32LE(file.length, 2);
  file.writeUInt32LE(HEADER_BYTES, 10);
  file.writeUInt32LE(40, 14);
  file.writeInt32LE(width, 18);
  file.writeInt32LE(height, 22);
  file.writeUInt16LE(1, 26);
  file.writeUInt16LE(24, 28);
  file.writeUInt32LE(stride * height, 34);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      file.set([blue, green, red], HEADER_BYTES + y * stride + x * 3);
    }
  }
  return file;
}

export class Library {
  constructor() {
    this.root = mkdtempSync(join(tmpdir(), 'diascope-library-'));
  }

  write(path, content, age) {
    const target = join(this.root, path);
    const part = join(dirname(target), `.${basename(target)}.part`);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(part, content);
    utimesSync(part, NEWEST - age, NEWEST - age);
    renameSync(part, target);
  }

  photo(path, { age = 0, width = 32, height = 24, color = [200, 90, 40] } = {}) {
    this.write(path, bmp(width, height, color), age);
  }

  video(path, { age = 0 } = {}) {
    this.write(path, 'not a playable video', age);
  }

  sound(path, { age = 0, seconds = 20 } = {}) {
    const size = 8000 * seconds;
    const file = Buffer.alloc(44 + size, 128);
    file.write('RIFF');
    file.writeUInt32LE(36 + size, 4);
    file.write('WAVEfmt ', 8);
    file.writeUInt32LE(16, 16);
    file.writeUInt16LE(1, 20);
    file.writeUInt16LE(1, 22);
    file.writeUInt32LE(8000, 24);
    file.writeUInt32LE(8000, 28);
    file.writeUInt16LE(1, 32);
    file.writeUInt16LE(8, 34);
    file.write('data', 36);
    file.writeUInt32LE(size, 40);
    this.write(path, file, age);
  }

  fill(count, { spacing = HOUR / 2, folder = 'Phone' } = {}) {
    const shapes = [[32, 24], [32, 24], [24, 32], [32, 18], [32, 24], [20, 20], [32, 24]];
    for (let index = 0; index < count; index += 1) {
      const [width, height] = shapes[index % shapes.length];
      this.photo(`${folder}/IMG_${String(index).padStart(5, '0')}.bmp`, {
        age: index * spacing, width, height, color: [index % 256, (index * 7) % 256, 120]
      });
    }
  }

  remove(path) {
    rmSync(join(this.root, path));
  }

  dispose() {
    rmSync(this.root, { recursive: true, force: true });
  }
}
