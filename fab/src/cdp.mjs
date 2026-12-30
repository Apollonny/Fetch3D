/**
 * Zero-dependency CDP driver: launch a real Chrome, attach to one target,
 * inject the capture hook before the page's own scripts run, and evaluate
 * against the page.
 *
 * WebSocket is Node's global (20+), fetch is global too — nothing to install.
 */

import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CANDIDATES = [
  process.env.CHROME_PATH,
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  process.env.LOCALAPPDATA && join(process.env.LOCALAPPDATA, 'Google/Chrome/Application/chrome.exe'),
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
].filter(Boolean);

export function findChrome() {
  for (const p of CANDIDATES) {
    if (p && existsSync(p)) return p;
  }
  throw new Error('Chrome/Edge not found — set CHROME_PATH to a chromium binary');
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export class Cdp {
  constructor(ws, targetId) {
    this.ws = ws;
    this.targetId = targetId;
    this.nextId = 1;
    this.pending = new Map();
    this.events = new Map();
    ws.addEventListener('message', (ev) => {
      let msg;
      try {
        msg = JSON.parse(typeof ev.data === 'string' ? ev.data : String(ev.data));
      } catch {
        return;
      }
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject, timer } = this.pending.get(msg.id);
        clearTimeout(timer);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(`${msg.error.message}${msg.error.data ? `: ${msg.error.data}` : ''}`));
        else resolve(msg.result);
        return;
      }
      if (msg.method) {
        const handlers = this.events.get(msg.method);
        if (handlers) [...handlers].forEach((h) => h(msg.params));
      }
    });
    const rejectAll = (err) => {
      for (const [, p] of this.pending) {
        clearTimeout(p.timer);
        p.reject(err);
      }
      this.pending.clear();
    };
    this._rejectAll = rejectAll;
    ws.addEventListener('close', () => rejectAll(new Error('CDP socket closed')));
    ws.addEventListener('error', () => rejectAll(new Error('CDP socket error')));
  }

  on(method, handler) {
    const list = this.events.get(method) ?? [];
    list.push(handler);
    this.events.set(method, list);
  }

  off(method, handler) {
    const list = this.events.get(method);
    if (!list) return;
    const idx = list.indexOf(handler);
    if (idx >= 0) list.splice(idx, 1);
  }

  send(method, params = {}, { timeout = 30_000 } = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`CDP timeout: ${method}`));
      }, timeout);
      this.pending.set(id, { resolve, reject, timer });
      try {
        this.ws.send(JSON.stringify({ id, method, params }));
      } catch (err) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(err);
      }
    });
  }

  async eval(expression, { timeout = 30_000, byValue = true } = {}) {
    const res = await this.send(
      'Runtime.evaluate',
      { expression, returnByValue: byValue, awaitPromise: true, userGesture: true },
      { timeout },
    );
    if (res.exceptionDetails) {
      const desc = res.exceptionDetails.exception?.description ?? res.exceptionDetails.text;
      throw new Error(`page eval failed: ${desc}`);
    }
    return res.result?.value;
  }

  close() {
    this._rejectAll?.(new Error('CDP session closed'));
    try {
      this.ws.close();
    } catch {
      /* already gone */
    }
  }
}

const activeSessions = new Set();
let hooksInstalled = false;
function installExitCleanup() {
  if (hooksInstalled) return;
  hooksInstalled = true;
  const cleanup = () => {
    for (const s of [...activeSessions]) s.close();
  };
  process.once('exit', cleanup);
  process.once('SIGINT', () => { cleanup(); process.exit(130); });
  process.once('SIGTERM', () => { cleanup(); process.exit(143); });
}

export class ChromeSession {
  constructor({ headed = false, port = 0, windowSize = '1280,900' } = {}) {
    installExitCleanup();
    this.binary = findChrome();
    this.headed = headed;
    this.port = port || 9200 + Math.floor(Math.random() * 400);
    this.windowSize = windowSize;
    this.proc = null;
    this.profileDir = null;
    this.cdp = null;
    activeSessions.add(this);
  }

  get endpoint() {
    return `http://127.0.0.1:${this.port}`;
  }

  async launch() {
    this.profileDir = mkdtempSync(join(tmpdir(), 'fabdope-'));
    const args = [
      `--remote-debugging-port=${this.port}`,
      `--user-data-dir=${this.profileDir}`,
      '--no-first-run',
      '--no-default-browser-check',
      '--disable-background-networking',
      '--disable-component-update',
      '--disable-sync',
      '--disable-features=Translate,MediaRouter,OptimizationHints',
      '--mute-audio',
      '--window-size=' + this.windowSize,
      'about:blank',
    ];
    if (this.headed) {
      args.unshift('--new-window');
    } else {
      args.unshift('--headless=new');
      args.splice(1, 0, '--hide-scrollbars');
      // Headless has no GPU: SwiftShader gives the viewer a real WebGL2 context.
      args.push('--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader');
    }
    this.proc = spawn(this.binary, args, { stdio: ['ignore', 'pipe', 'pipe'] });
    let spawnErr = null;
    this.proc.on('error', (err) => { spawnErr = err; });
    this.proc.stderr?.on('data', () => {});
    this.proc.stdout?.on('data', () => {});

    const deadline = Date.now() + 25_000;
    let version = null;
    while (Date.now() < deadline) {
      if (spawnErr) {
        this.close();
        throw spawnErr;
      }
      try {
        const res = await fetch(`${this.endpoint}/json/version`);
        if (res.ok) {
          version = await res.json();
          break;
        }
      } catch {
        /* not up yet */
      }
      await sleep(200);
    }
    if (!version) {
      this.close();
      throw new Error(`Chrome did not expose CDP on port ${this.port}`);
    }
    return version;
  }

  async attach() {
    let wsUrl = null;
    let targetId = null;
    const deadline = Date.now() + 15_000;
    while (Date.now() < deadline && !wsUrl) {
      const listRes = await fetch(`${this.endpoint}/json/list`);
      const list = await listRes.json();
      const page = list.find((t) => t.type === 'page' && t.webSocketDebuggerUrl);
      if (page) {
        wsUrl = page.webSocketDebuggerUrl;
        targetId = page.id;
        break;
      }
      await res_new(this.endpoint);
      await sleep(250);
    }
    if (!wsUrl) throw new Error('no page target to attach to');
    const ws = new WebSocket(wsUrl);
    await new Promise((resolve, reject) => {
      const t = setTimeout(() => {
        try { ws.close(); } catch { /* ignore */ }
        reject(new Error('CDP socket open timeout'));
      }, 15_000);
      ws.addEventListener('open', () => { clearTimeout(t); resolve(); }, { once: true });
      ws.addEventListener('error', () => { clearTimeout(t); reject(new Error('CDP socket error')); }, { once: true });
    });
    this.cdp = new Cdp(ws, targetId);
    await this.cdp.send('Page.enable');
    await this.cdp.send('Runtime.enable');
    return this.cdp;
  }

  /** Inject a script that runs before every document in this target. */
  async addInitScript(source) {
    return this.cdp.send('Page.addScriptToEvaluateOnNewDocument', { source });
  }

  async navigate(url, { timeout = 60_000 } = {}) {
    let timer = null;
    let onLoad = null;
    try {
      const loaded = new Promise((resolve) => {
        onLoad = resolve;
        this.cdp.on('Page.loadEventFired', onLoad);
      });
      await this.cdp.send('Page.navigate', { url });
      const timedOut = new Promise((resolve) => {
        timer = setTimeout(resolve, timeout);
      });
      await Promise.race([loaded, timedOut]);
    } finally {
      if (timer) clearTimeout(timer);
      if (onLoad) this.cdp?.off('Page.loadEventFired', onLoad);
    }
  }

  close() {
    activeSessions.delete(this);
    this.cdp?.close();
    this.cdp = null;
    if (this.proc && !this.proc.killed) {
      try {
        this.proc.kill('SIGKILL');
      } catch {
        /* already dead */
      }
    }
    this.proc = null;
    if (this.profileDir) {
      const dir = this.profileDir;
      this.profileDir = null;
      try {
        rmSync(dir, { recursive: true, force: true });
      } catch {
        /* chrome may still hold a lock; OS cleans temp */
      }
    }
  }
}

async function res_new(endpoint) {
  try {
    await fetch(`${endpoint}/json/new?about:blank`, { method: 'PUT' });
  } catch {
    /* older builds only accept GET; ignore */
  }
}

/** Waits until the page exposes `predicate` as truthy, or throws. */
export async function waitFor(cdp, expression, { timeout = 60_000, interval = 250, label = 'condition' } = {}) {
  const deadline = Date.now() + timeout;
  let last = null;
  while (Date.now() < deadline) {
    try {
      last = await cdp.eval(expression, { timeout: 10_000 });
    } catch (err) {
      last = { err: err.message };
    }
    if (last === true) return true;
    await sleep(interval);
  }
  throw new Error(`timed out waiting for ${label} (last: ${JSON.stringify(last)})`);
}
