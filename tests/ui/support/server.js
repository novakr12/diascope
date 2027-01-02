import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

const BINARY = resolve(process.env.DIASCOPE_BIN ?? join(import.meta.dirname, '../../../target/release/diascope'));
const START_TIMEOUT_MS = 30_000;

export class Server {
  constructor(library) {
    this.library = library;
    this.home = mkdtempSync(join(tmpdir(), 'diascope-home-'));
    this.port = 0;
  }

  get url() {
    return `http://127.0.0.1:${this.port}`;
  }

  async start(options = []) {
    const args = ['--serve', '--host', '127.0.0.1', '--port', String(this.port), '--dir', this.library.root, ...options];
    const env = {
      PATH: process.env.PATH,
      SystemRoot: process.env.SystemRoot,
      HOME: this.home,
      TZ: 'Europe/Zagreb',
      DIASCOPE_CACHE_DIR: join(this.home, 'cache'),
      XDG_CONFIG_HOME: join(this.home, 'config'),
      XDG_CACHE_HOME: join(this.home, 'xdg-cache'),
      XDG_DATA_HOME: join(this.home, 'data'),
      APPDATA: join(this.home, 'config'),
      LOCALAPPDATA: join(this.home, 'xdg-cache')
    };
    this.process = spawn(BINARY, args, { env, stdio: ['ignore', 'pipe', 'pipe'] });
    await this.waitForStart(options.includes('--share'));
  }

  async waitForStart(isShared) {
    const log = [];
    const timeout = setTimeout(() => this.process.kill('SIGKILL'), START_TIMEOUT_MS);
    this.process.stderr.on('data', (chunk) => log.push(chunk));
    let isServing = false;
    this.shareLink = '';
    for await (const line of createInterface({ input: this.process.stdout })) {
      log.push(`${line}\n`);
      const [, port, key] = line.match(/:(\d+)\/open#(\S+)/) ?? [];
      if (key) this.shareLink = `http://127.0.0.1:${port}/open#${key}`;
      const serving = line.match(/serving at http:\/\/[^:]+:(\d+)/);
      if (serving) {
        this.port = Number(serving[1]);
        isServing = true;
      }
      if (isServing && Boolean(this.shareLink) === isShared && log.some((entry) => String(entry).includes('indexed'))) {
        clearTimeout(timeout);
        this.process.stdout.resume();
        return;
      }
    }
    throw new Error(`diascope did not start:\n${log.join('')}`);
  }

  async stop() {
    if (this.process.exitCode !== null || this.process.signalCode !== null) return;
    const exited = once(this.process, 'exit');
    this.process.kill('SIGKILL');
    await exited;
  }

  async dispose() {
    await this.stop();
    rmSync(this.home, { recursive: true, force: true });
  }
}
