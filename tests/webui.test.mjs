import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildCommand,
  createApiClient,
  enrichAppLabels,
  enrichAppMeta,
  getAppIconUrl,
  isCoreProtectedPackage,
  isValidPackageName,
  validateApps,
  validateStatus,
} from '../module/webroot/api.mjs';
import {
  classifyLogLine,
  filterApps,
  filterLogs,
  formatClock,
  formatOutcome,
  mountApp,
  parseColorLuminance,
  reconcileAppsWithStatus,
  resolveEffectiveTheme,
} from '../module/webroot/app.mjs';

function makeValidStatus(overrides = {}) {
  return {
    ok: true,
    daemon: {
      running: true,
      pid: 2468,
      paused: false,
      disabled: false,
      framework: 'KernelSU',
      startedAt: 1700000000,
      stopCount: 5,
      skippedCount: 2,
      taskCount: 9,
      lastEventAt: 1700000050,
      activeFg: 'com.android.launcher3',
      lastStoppedPkg: 'com.example.game',
      lastError: '',
      protectedLauncher: 'com.android.launcher3',
      protectedImes: ['com.google.android.inputmethod.latin'],
      ...overrides.daemon,
    },
    config: {
      mode: 'whitelist',
      delayMs: 800,
      skipActiveAudio: true,
      allowSystemApps: false,
      logLevel: 'info',
      purgeOnUninstall: false,
      ...overrides.config,
    },
    whitelist: ['com.tencent.mm'],
    blacklist: ['com.example.bloat'],
    history: [
      {
        ts: 1700000050,
        time: '2026-12-02 18:40:00',
        pkg: 'com.example.game',
        reason: 'removeTask',
        outcome: 'stopped',
        detail: 'ok',
      },
    ],
    logs: [
      '[2026-12-02 18:39:50] [INFO] SwipeReaper v1.0.0 starting',
      '[2026-12-02 18:40:00] [WARN] logcat stream disconnected; reconnecting in 1s',
    ],
    ...overrides,
  };
}

function makeValidApps() {
  return {
    ok: true,
    mode: 'whitelist',
    apps: [
      {
        pkg: 'com.tencent.mm',
        thirdParty: true,
        whitelisted: true,
        blacklisted: false,
        coreProtected: false,
        defaultLauncher: false,
        activeIme: false,
        target: false,
      },
      {
        pkg: 'com.example.game',
        thirdParty: true,
        whitelisted: false,
        blacklisted: false,
        coreProtected: false,
        defaultLauncher: false,
        activeIme: false,
        target: true,
      },
      {
        pkg: 'com.android.systemui',
        thirdParty: false,
        whitelisted: false,
        blacklisted: false,
        coreProtected: true,
        defaultLauncher: false,
        activeIme: false,
        target: false,
      },
    ],
  };
}

test('package validator, core-protection check, and buildCommand allowlist reject unsafe inputs', () => {
  assert.equal(isValidPackageName('com.tencent.mm'), true);
  assert.equal(isValidPackageName('io.github.foo_bar2.app'), true);
  assert.equal(isValidPackageName('invalid'), false);
  assert.equal(isValidPackageName('com.bad;rm'), false);

  assert.equal(isCoreProtectedPackage('android'), true);
  assert.equal(isCoreProtectedPackage('com.android.systemui'), true);
  assert.equal(isCoreProtectedPackage('io.github.a13e300.ksuwebui'), true);
  assert.equal(isCoreProtectedPackage('com.dergoogler.mmrl.wx'), true);
  assert.equal(isCoreProtectedPackage('org.lsposed.manager'), true);
  assert.equal(isCoreProtectedPackage('com.android.providers.media'), true);
  assert.equal(isCoreProtectedPackage('com.tencent.mm'), false);

  assert.match(buildCommand('status'), /control\.sh status$/);
  assert.match(buildCommand('toggle-pause'), /control\.sh toggle-pause$/);
  assert.match(buildCommand('set-paused', ['true']), /control\.sh set-paused true$/);
  assert.match(buildCommand('set-paused', [false]), /control\.sh set-paused false$/);
  assert.throws(() => buildCommand('set-paused', []));
  assert.throws(() => buildCommand('set-paused', ['maybe']));
  assert.throws(() => buildCommand('set-paused', ['false', 'true']));
  assert.match(buildCommand('set-config', ['MODE', 'blacklist']), /set-config MODE blacklist$/);
  assert.match(buildCommand('set-config', ['DELAY_MS', '1500']), /set-config DELAY_MS 1500$/);
  assert.match(buildCommand('list-toggle', ['whitelist', 'com.tencent.mm']), /list-toggle whitelist com\.tencent\.mm$/);
  assert.match(buildCommand('list-remove', ['blacklist', 'com.android.systemui']), /list-remove blacklist com\.android\.systemui$/);

  // Stateful toString() object must not bypass validation via double coercion
  let calls = 0;
  const evilPkg = {
    toString() {
      calls += 1;
      return calls === 1 ? 'com.tencent.mm' : 'com.tencent.mm;id';
    },
  };
  assert.equal(buildCommand('list-add', ['whitelist', evilPkg]).endsWith('com.tencent.mm'), true);

  assert.equal(getAppIconUrl('com.tencent.mm'), 'ksu://icon/com.tencent.mm');
  assert.equal(getAppIconUrl('android'), 'ksu://icon/android');
  assert.equal(getAppIconUrl('com.bad;rm'), '');
  assert.equal(getAppIconUrl(''), '');

  for (const ms of ['0100', '00100', '000100', '100.0', '1e3', '+100', ' 100', '100 ']) {
    assert.throws(() => buildCommand('set-config', ['DELAY_MS', ms]));
  }
  assert.match(buildCommand('set-config', ['DELAY_MS', '1234']), /set-config DELAY_MS 1234$/);
  assert.throws(() => buildCommand('set-config', ['DELAY_MS', '50']));
  assert.throws(() => buildCommand('set-config', ['DELAY_MS', '99999']));
  assert.throws(() => buildCommand('set-config', ['MODE', 'invalid']));
  assert.throws(() => buildCommand('list-add', ['whitelist', 'com.evil;id']));
  assert.throws(() => buildCommand('exec-raw', ['whoami']));
});

test('validateStatus, validateApps, and createApiClient enforce schema, FIFO serialization, and timeout safety', async () => {
  const valid = makeValidStatus();
  assert.equal(validateStatus(valid), valid);
  assert.throws(() => validateStatus({ ...valid, config: { ...valid.config, mode: 'other' } }));
  assert.throws(() => validateStatus({ ...valid, daemon: { ...valid.daemon, protectedImes: 'bad' } }));
  assert.throws(() => validateStatus({ ...valid, history: [null] }));
  assert.throws(() => validateStatus({ ...valid, logs: [123] }));

  const apps = makeValidApps();
  assert.equal(validateApps(apps), apps);
  assert.throws(() => validateApps({ ok: true, apps: [{ pkg: 123 }] }));

  const noBridge = createApiClient(() => Promise.resolve({ errno: 0, stdout: '{}' }), () => false);
  await assert.rejects(() => noBridge('status'), /KernelSU.*APatch/);

  let mode = 'fail';
  const client = createApiClient(
    () => {
      if (mode === 'fail') {
        return Promise.resolve({ errno: 1, stdout: JSON.stringify({ ok: false, message: '拒绝访问' }) });
      }
      return Promise.resolve({ errno: 0, stdout: JSON.stringify(makeValidStatus()) });
    },
    () => true,
  );
  await assert.rejects(() => client('status'), /拒绝访问/);
  mode = 'ok';
  const res = await client('status');
  assert.equal(res.daemon.pid, 2468);

  // Verify FIFO serialization & timeout holding lock until prior executor finishes
  let activeExec = 0;
  let maxConcurrent = 0;
  const order = [];
  let releaseFirst;
  const firstGate = new Promise(r => { releaseFirst = r; });

  const fifoClient = createApiClient(
    async cmd => {
      activeExec += 1;
      maxConcurrent = Math.max(maxConcurrent, activeExec);
      order.push(cmd.split(' ').pop());
      try {
        if (cmd.endsWith('clear-logs')) {
          await firstGate;
        }
        return { errno: 0, stdout: JSON.stringify(cmd.endsWith('status') ? makeValidStatus() : { ok: true, message: 'ok' }) };
      } finally {
        activeExec -= 1;
      }
    },
    () => true,
    { timeoutMs: 30 },
  );

  const p1 = fifoClient('clear-logs');
  const p2 = fifoClient('status');
  await assert.rejects(() => p1, /超时/);
  await assert.rejects(() => p2, /超时/);
  // While first exec is still held, second exec must NOT have run concurrently.
  assert.equal(maxConcurrent, 1);
  assert.deepEqual(order, ['clear-logs']);

  releaseFirst();
  await new Promise(r => setTimeout(r, 15));
  const p3 = await fifoClient('status');
  assert.equal(p3.ok, true);
  assert.equal(maxConcurrent, 1);
});

test('a bridge that never settles keeps FIFO closed and explains recovery without implying refresh can release it', async () => {
  const calls = [];
  const neverSettlingClient = createApiClient(
    command => {
      calls.push(command);
      return new Promise(() => {});
    },
    () => true,
    { timeoutMs: 20 },
  );

  const results = await Promise.allSettled([
    neverSettlingClient('clear-logs'),
    neverSettlingClient('status'),
  ]);
  assert.equal(results[0].status, 'rejected');
  assert.equal(results[1].status, 'rejected');
  assert.match(results[0].reason.message, /响应超时.*后台执行尚未确认结束.*重新打开 WebUI/);
  assert.match(results[1].reason.message, /等待超时.*本次操作未执行.*重新打开 WebUI/);
  for (const result of results) {
    assert.doesNotMatch(result.reason.message, /点击刷新重试/);
  }

  // Another refresh after both deadlines must not launch alongside the unresolved command.
  await assert.rejects(() => neverSettlingClient('status'), /本次操作未执行/);
  assert.equal(calls.length, 1);
  assert.match(calls[0], /control\.sh clear-logs$/);
});

test('enrichAppLabels and enrichAppMeta chunk asynchronously, skip cached items, and recover from failing slices', async () => {
  const prevKsu = globalThis.ksu;
  const queries = [];
  globalThis.ksu = {
    pm() {
      return {
        version: () => 2,
        getPackagesInfo(json) {
          const pkgs = JSON.parse(json);
          queries.push(pkgs);
          if (pkgs.includes('com.missing.app')) {
            throw new Error('NameNotFoundException');
          }
          return JSON.stringify(pkgs.map((p, idx) => ({
            packageName: p,
            appLabel: `Label:${p}`,
            versionName: `1.${idx}.0`,
            uid: 10100 + idx,
            isSystem: p.startsWith('com.android.'),
          })));
        },
      };
    },
  };
  try {
    const existing = new Map([['com.cached.app', 'Cached']]);
    const batches = [];
    const result = await enrichAppLabels(
      ['com.cached.app', 'com.a.one', 'com.missing.app', 'com.b.two'],
      {
        existingLabels: existing,
        batchSize: 3,
        yieldFn: () => Promise.resolve(),
        onBatch: m => batches.push(new Map(m)),
      },
    );
    assert.equal(result.has('com.cached.app'), false);
    assert.equal(result.get('com.a.one'), 'Label:com.a.one');
    assert.equal(result.get('com.b.two'), 'Label:com.b.two');
    assert.equal(result.has('com.missing.app'), false);
    assert.equal(batches.length, 1);
    assert.ok(!queries.some(q => q.includes('com.cached.app')));

    const metaRes = await enrichAppMeta(['com.a.one', 'com.android.shell'], { batchSize: 10 });
    assert.deepEqual(metaRes.get('com.android.shell'), {
      label: 'Label:com.android.shell',
      versionName: '1.1.0',
      versionCode: null,
      uid: 10101,
      isSystem: true,
    });
  } finally {
    if (prevKsu === undefined) delete globalThis.ksu;
    else globalThis.ksu = prevKsu;
  }
});

test('UI formatters, filters, luminance parser, and theme resolver behave consistently', () => {
  assert.equal(formatClock(0), '—');
  assert.match(formatClock(1700000000), /^\d{2}:\d{2}:\d{2}$/);
  assert.equal(formatOutcome('stopped', 'ok').tone, 'ok');
  assert.equal(formatOutcome('skipped', 'active-audio').label, '已跳过 · 正在播放音频');
  assert.equal(formatOutcome('error', 'exit=1').label, '强停失败 · exit=1');
  assert.equal(formatOutcome('error', 'fail').tone, 'bad');

  const lines = ['[1] [INFO] ok', '[2] [WARN] reconnecting', '[3] [ERROR] failed'];
  assert.equal(classifyLogLine(lines[1]), 'warn');
  assert.equal(classifyLogLine(lines[2]), 'error');
  assert.deepEqual(filterLogs(lines, '', false), [lines[2], lines[1], lines[0]]);
  assert.deepEqual(filterLogs(lines, '', true), [lines[2], lines[1]]);

  const apps = [
    ...makeValidApps().apps,
    {
      pkg: 'com.vendor.sysbloat',
      thirdParty: false,
      whitelisted: false,
      blacklisted: true,
      coreProtected: false,
      defaultLauncher: false,
      activeIme: false,
      target: true,
    },
  ];
  assert.equal(filterApps(apps, '', 'checked', 'whitelist').length, 2);
  assert.equal(filterApps(apps, 'systemui', 'all', 'whitelist').length, 1);
  assert.equal(filterApps(apps, '', 'system', 'whitelist').length, 2);
  assert.equal(filterApps(apps, '', 'target', 'whitelist').length, 2);
  assert.equal(filterApps(apps, '', 'all', 'whitelist', new Map(), { showSystemApps: false }).length, 2);
  const pkgDesc = filterApps(apps, '', 'all', 'whitelist', new Map(), { sortBy: 'pkg', reverseOrder: true });
  assert.equal(pkgDesc[0].pkg, 'com.vendor.sysbloat');
  const namedAsc = filterApps(
    apps,
    '',
    'all',
    'whitelist',
    new Map([
      ['com.tencent.mm', 'WeChat'],
      ['com.example.game', 'Alpha Game'],
    ]),
    { sortBy: 'name', showSystemApps: false },
  );
  assert.deepEqual(namedAsc.map(a => a.pkg), ['com.example.game', 'com.tencent.mm']);

  assert.equal(parseColorLuminance('#00000000'), null);
  assert.equal(parseColorLuminance('rgba(0, 0, 0, 0)'), null);
  assert.equal(parseColorLuminance('transparent'), null);
  assert.ok(parseColorLuminance('hsl(0, 0%, 100%)') > 0.99);
  assert.ok(parseColorLuminance('hsl(0, 0%, 0%)') < 0.01);

  assert.equal(resolveEffectiveTheme('auto', 'dark', 'light', false), 'dark');
  assert.equal(resolveEffectiveTheme('auto', 'light', 'dark', false), 'dark');
  assert.equal(resolveEffectiveTheme('auto', 'light', 'dark', true), 'light');
  assert.equal(resolveEffectiveTheme('dark', 'light', 'light', true), 'dark');
});

class FakeClassList {
  constructor() { this.set = new Set(); }
  add(...names) { names.forEach(n => this.set.add(n)); }
  remove(...names) { names.forEach(n => this.set.delete(n)); }
  toggle(name, force) {
    if (force === undefined) {
      if (this.set.has(name)) { this.set.delete(name); return false; }
      this.set.add(name); return true;
    }
    if (force) this.set.add(name); else this.set.delete(name);
    return Boolean(force);
  }
  contains(name) { return this.set.has(name); }
}

function toCamel(attr) {
  return attr.replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
}

function matchesSelector(node, selector) {
  if (!selector) return false;
  let rest = selector.trim();
  const idMatch = rest.match(/#([A-Za-z0-9_-]+)/);
  if (idMatch) {
    if (node.id !== idMatch[1]) return false;
    rest = rest.replace(idMatch[0], '');
  }
  const attrMatches = [...rest.matchAll(/\[([A-Za-z0-9_-]+)(?:=["']?([^"'\]]*)["']?)?\]/g)];
  for (const m of attrMatches) {
    const attrName = m[1];
    const expected = m[2];
    let val = node.getAttribute(attrName);
    if (val === null && attrName.startsWith('data-')) {
      const dsKey = toCamel(attrName.slice(5));
      if (dsKey in node.dataset) val = String(node.dataset[dsKey]);
    }
    if (val === null) return false;
    if (expected !== undefined && val !== expected) return false;
    rest = rest.replace(m[0], '');
  }
  const classMatches = [...rest.matchAll(/\.([A-Za-z0-9_-]+)/g)];
  for (const m of classMatches) {
    const classes = String(node.className).split(/\s+/).filter(Boolean);
    if (!classes.includes(m[1])) return false;
  }
  return Boolean(idMatch || attrMatches.length || classMatches.length);
}

class FakeElement {
  constructor(tagName = 'div', id = '') {
    this.tagName = tagName.toUpperCase();
    this.id = id;
    this.className = '';
    this.classList = new FakeClassList();
    this.attributes = new Map();
    this.dataset = {};
    this.style = {};
    this.children = [];
    this.parentNode = null;
    this.listeners = new Map();
    this.hidden = false;
    this.disabled = false;
    this.checked = false;
    this.value = '';
    this.tabIndex = 0;
    this.scrollTop = 0;
    this._text = '';
  }
  get textContent() {
    if (this.children.length === 0) return this._text;
    return this._text + this.children.map(c => c.textContent).join('');
  }
  set textContent(v) {
    this._text = String(v ?? '');
    this.children = [];
  }
  setAttribute(k, v) {
    this.attributes.set(k, String(v));
    if (k === 'id') this.id = String(v);
    if (k === 'class') this.className = String(v);
    if (k.startsWith('data-')) this.dataset[toCamel(k.slice(5))] = String(v);
  }
  getAttribute(k) {
    if (k === 'id') return this.id;
    return this.attributes.has(k) ? this.attributes.get(k) : null;
  }
  appendChild(child) {
    if (child.tagName === 'FRAGMENT') {
      for (const nested of child.children) this.appendChild(nested);
      return child;
    }
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  removeChild(child) {
    const idx = this.children.indexOf(child);
    if (idx >= 0) {
      this.children.splice(idx, 1);
      child.parentNode = null;
    }
    return child;
  }
  replaceChildren(...nodes) {
    this.children = [];
    this._text = '';
    for (const node of nodes) this.appendChild(node);
  }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  dispatchEvent(ev) {
    ev.target = ev.target || this;
    ev.preventDefault = ev.preventDefault || (() => {});
    ev.stopPropagation = ev.stopPropagation || (() => { ev._stopped = true; });
    for (const fn of this.listeners.get(ev.type) || []) fn(ev);
    if (!ev._stopped && this.parentNode) this.parentNode.dispatchEvent(ev);
  }
  click() { this.dispatchEvent({ type: 'click', target: this }); }
  closest(selector) {
    let cur = this;
    while (cur) {
      if (matchesSelector(cur, selector)) return cur;
      cur = cur.parentNode;
    }
    return null;
  }
  querySelector(selector) {
    return this.querySelectorAll(selector)[0] || null;
  }
  querySelectorAll(selector) {
    const out = [];
    const walk = node => {
      for (const child of node.children) {
        if (matchesSelector(child, selector)) out.push(child);
        walk(child);
      }
    };
    walk(this);
    return out;
  }
  focus() {}
}

function createFakeDoc() {
  const byId = new Map();
  const root = new FakeElement('body');
  const docListeners = new Map();
  const reg = (tag, id, cls = '', attrs = {}) => {
    const el = new FakeElement(tag, id);
    if (cls) el.className = cls;
    for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
    if (id) byId.set(id, el);
    root.appendChild(el);
    return el;
  };

  reg('span', 'connection-pill');
  const themeBtn = reg('button', 'btn-theme');
  for (const t of ['auto', 'light', 'dark']) {
    const svg = new FakeElement('svg');
    svg.dataset.themeIcon = t;
    themeBtn.appendChild(svg);
  }
  reg('button', 'refresh');
  reg('div', 'error-banner');
  reg('div', 'hero-card');
  reg('span', 'status-dot');
  reg('strong', 'daemon-status');
  reg('span', 'daemon-pid');
  reg('span', 'daemon-fw');
  reg('p', 'daemon-message');
  reg('button', 'btn-start');
  reg('button', 'btn-pause');
  reg('strong', 'stop-count');
  reg('strong', 'skipped-count');
  reg('span', 'list-count-label');
  reg('strong', 'list-count');
  reg('span', 'active-mode-foot');
  reg('span', 'updated-at');
  reg('span', 'quick-config-summary');
  reg('button', 'toggle-quick-config');
  reg('div', 'quick-config-body');
  const qModeW = reg('button', '', 'mode-seg-btn');
  qModeW.dataset.modeOption = 'whitelist';
  const qModeB = reg('button', '', 'mode-seg-btn');
  qModeB.dataset.modeOption = 'blacklist';
  reg('form', 'quick-delay-form');
  reg('input', 'quick-delay-input');
  reg('button', 'quick-save-delay');
  const qAudio = reg('button', 'quick-switch-skip-audio', 'switch config-switch');
  qAudio.dataset.configKey = 'SKIP_ACTIVE_AUDIO';
  const qSys = reg('button', 'quick-switch-allow-system', 'switch config-switch');
  qSys.dataset.configKey = 'ALLOW_SYSTEM_APPS';

  reg('h2', 'apps-list-title');
  reg('p', 'apps-mode-hint');
  reg('button', 'toggle-show-system');
  reg('button', 'btn-apps-menu');
  const optionsMenu = reg('div', 'apps-options-menu');
  optionsMenu.hidden = true;
  for (const s of ['selected', 'name', 'pkg']) {
    const sb = new FakeElement('button');
    sb.dataset.sortOption = s;
    optionsMenu.appendChild(sb);
  }
  const menuShowSys = new FakeElement('button', 'menu-show-system');
  byId.set('menu-show-system', menuShowSys);
  optionsMenu.appendChild(menuShowSys);
  const menuRev = new FakeElement('button', 'menu-reverse-order');
  byId.set('menu-reverse-order', menuRev);
  optionsMenu.appendChild(menuRev);
  const menuManual = new FakeElement('button', 'menu-toggle-manual');
  byId.set('menu-toggle-manual', menuManual);
  optionsMenu.appendChild(menuManual);
  const reloadBtn = new FakeElement('button', 'reload-apps');
  byId.set('reload-apps', reloadBtn);
  optionsMenu.appendChild(reloadBtn);

  reg('input', 'app-search');
  const searchClear = reg('button', 'app-search-clear');
  searchClear.hidden = true;
  for (const f of ['all', 'checked', 'target', 'thirdParty']) {
    const c = reg('button', '', 'app-filter-chip');
    c.dataset.appFilter = f;
  }
  const scopeBar = reg('div', 'apps-scope-bar');
  scopeBar.hidden = true;
  const scopeText = new FakeElement('span', 'apps-scope-text');
  byId.set('apps-scope-text', scopeText);
  scopeBar.appendChild(scopeText);
  const revealBtn = new FakeElement('button', 'btn-reveal-system');
  byId.set('btn-reveal-system', revealBtn);
  scopeBar.appendChild(revealBtn);

  const manualWrap = reg('div', 'manual-pkg-wrap');
  manualWrap.hidden = true;
  const manualForm = new FakeElement('form', 'manual-pkg-form');
  byId.set('manual-pkg-form', manualForm);
  const pkgListSelect = new FakeElement('select', 'manual-pkg-list');
  pkgListSelect.value = 'whitelist';
  byId.set('manual-pkg-list', pkgListSelect);
  manualForm.appendChild(pkgListSelect);
  const pkgInput = new FakeElement('input', 'manual-pkg-input');
  byId.set('manual-pkg-input', pkgInput);
  manualForm.appendChild(pkgInput);
  const pkgAdd = new FakeElement('button', 'manual-pkg-add');
  byId.set('manual-pkg-add', pkgAdd);
  manualForm.appendChild(pkgAdd);
  manualWrap.appendChild(manualForm);

  reg('div', 'apps-list', 'package-list app-card-list');
  reg('div', 'apps-pagination');

  reg('p', 'history-count');
  reg('div', 'history-list');
  reg('p', 'log-count');
  reg('button', 'copy-logs');
  reg('button', 'clear-logs');
  const clearHint = reg('span', 'clear-hint');
  clearHint.hidden = true;
  reg('input', 'log-search');
  reg('input', 'log-errors-only');
  reg('div', 'logs');

  for (const m of ['whitelist', 'blacklist']) {
    const b = reg('button', '', 'mode-seg-btn');
    b.dataset.modeOption = m;
  }
  reg('form', 'delay-form');
  reg('input', 'delay-input');
  reg('button', 'save-delay');
  for (const d of ['300', '500', '800', '1500', '3000']) {
    const c = reg('button', '', 'chip-btn');
    c.dataset.delay = d;
  }
  const sAudio = reg('button', 'switch-skip-audio', 'switch config-switch');
  sAudio.dataset.configKey = 'SKIP_ACTIVE_AUDIO';
  const sSys = reg('button', 'switch-allow-system', 'switch config-switch');
  sSys.dataset.configKey = 'ALLOW_SYSTEM_APPS';
  const sPurge = reg('button', 'switch-purge-uninstall', 'switch config-switch');
  sPurge.dataset.configKey = 'PURGE_ON_UNINSTALL';
  for (const l of ['warn', 'info', 'debug']) {
    const c = reg('button', '', 'log-level-chip');
    c.dataset.logLevel = l;
  }
  reg('div', 'protected-summary');
  reg('button', 'btn-restart-daemon');
  reg('button', 'btn-reset-config');
  const resetHint = reg('span', 'reset-hint');
  resetHint.hidden = true;

  reg('button', 'tab-apps', 'tab-btn', { 'aria-controls': 'panel-apps', 'aria-selected': 'true' });
  reg('button', 'tab-logs', 'tab-btn', { 'aria-controls': 'panel-logs', 'aria-selected': 'false' });
  reg('button', 'tab-policy', 'tab-btn', { 'aria-controls': 'panel-policy', 'aria-selected': 'false' });
  reg('span', 'tab-apps-badge');
  reg('span', 'tab-logs-badge');
  reg('section', 'panel-apps', 'panel');
  reg('section', 'panel-logs', 'panel');
  reg('section', 'panel-policy', 'panel');
  reg('div', 'toast');

  return {
    documentElement: new FakeElement('html'),
    body: root,
    readyState: 'complete',
    visibilityState: 'visible',
    activeElement: null,
    getElementById: id => byId.get(id) || root.querySelector(`#${id}`),
    querySelectorAll: sel => root.querySelectorAll(sel),
    createElement: tag => new FakeElement(tag),
    createDocumentFragment: () => new FakeElement('fragment'),
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = docListeners.get(type);
      if (!arr) return;
      const idx = arr.indexOf(fn);
      if (idx >= 0) arr.splice(idx, 1);
    },
    dispatchDocEvent(type) {
      for (const fn of [...(docListeners.get(type) || [])]) fn({ type });
    },
  };
}

test('mountApp end-to-end renders status/apps and handles pause, list toggle, and reset confirmation', async () => {
  const doc = createFakeDoc();
  const calls = [];
  const statusData = makeValidStatus();
  const appsData = makeValidApps();

  const api = async (cmd, ...args) => {
    calls.push([cmd, ...args]);
    if (cmd === 'status') return structuredClone(statusData);
    if (cmd === 'apps') return structuredClone(appsData);
    if (cmd === 'set-paused') {
      statusData.daemon.paused = args[0] === 'true';
      return { ok: true, message: statusData.daemon.paused ? '已暂停划卡自动强停' : '已恢复划卡自动强停' };
    }
    if (cmd === 'list-add' || cmd === 'list-remove') {
      const target = appsData.apps.find(a => a.pkg === args[1]);
      if (target) {
        if (args[0] === 'whitelist') {
          target.whitelisted = cmd === 'list-add';
          if (target.whitelisted && !statusData.whitelist.includes(args[1])) statusData.whitelist.push(args[1]);
          if (!target.whitelisted) statusData.whitelist = statusData.whitelist.filter(p => p !== args[1]);
        } else {
          target.blacklisted = cmd === 'list-add';
          if (target.blacklisted && !statusData.blacklist.includes(args[1])) statusData.blacklist.push(args[1]);
          if (!target.blacklisted) statusData.blacklist = statusData.blacklist.filter(p => p !== args[1]);
        }
      }
      return { ok: true, message: 'updated' };
    }
    if (cmd === 'set-config' && args[0] === 'DELAY_MS') {
      statusData.config.delayMs = Number(args[1]);
      return { ok: true, message: 'updated' };
    }
    if (cmd === 'clear-logs') {
      statusData.logs = [];
      statusData.history = [];
      return { ok: true, message: 'cleared' };
    }
    return { ok: true, message: 'ok' };
  };

  const ctrl = mountApp(doc, api, { autoPollMs: 0, nowSec: () => 1700000100 });
  await new Promise(r => setTimeout(r, 20));

  assert.equal(doc.getElementById('daemon-status').textContent, '监听运行中');
  assert.equal(doc.getElementById('stop-count').textContent, '5');
  assert.match(doc.getElementById('quick-config-summary').textContent, /白名单 · 800ms · 音频豁免/);

  // Default showSystemApps = false hides system apps and reveals scope hint bar
  assert.equal(doc.getElementById('apps-list').querySelectorAll('.switch').length, 2);
  assert.equal(doc.getElementById('apps-scope-bar').hidden, false);
  assert.match(doc.getElementById('apps-scope-text').textContent, /1 个系统应用/);

  // Clicking the app card outside .switch toggles the target card cleanly
  const gameCard = doc.getElementById('apps-list').querySelectorAll('.app-card')[1];
  assert.ok(gameCard);
  assert.ok(gameCard.querySelectorAll('.app-icon-fallback').length === 1);
  gameCard.click();
  await new Promise(r => setTimeout(r, 20));
  assert.ok(statusData.whitelist.includes('com.example.game'));

  // Toggle system apps visible via toolbar button -> reveals com.android.systemui & hides hint bar
  doc.getElementById('toggle-show-system').click();
  assert.equal(doc.getElementById('apps-list').querySelectorAll('.switch').length, 3);
  assert.equal(doc.getElementById('apps-scope-bar').hidden, true);
  assert.equal(doc.getElementById('toggle-show-system').getAttribute('aria-pressed'), 'true');

  // Clicking a core-protected card explains protection guard in toast
  const sysCard = doc.getElementById('apps-list').querySelectorAll('.app-card')[2];
  sysCard.click();
  assert.match(doc.getElementById('toast').textContent, /核心\/桌面\/输入法保护/);

  // Quick-config delay form updates DELAY_MS directly and syncs #panel-policy
  doc.getElementById('quick-delay-input').value = '1200';
  doc.getElementById('quick-delay-form').dispatchEvent({ type: 'submit' });
  await new Promise(r => setTimeout(r, 20));
  assert.equal(statusData.config.delayMs, 1200);
  assert.equal(doc.getElementById('delay-input').value, '1200');
  assert.match(doc.getElementById('quick-config-summary').textContent, /1200ms/);

  // Collapsing & expanding quick-config card works cleanly
  doc.getElementById('toggle-quick-config').click();
  assert.equal(doc.getElementById('quick-config-body').hidden, true);
  doc.getElementById('toggle-quick-config').click();
  assert.equal(doc.getElementById('quick-config-body').hidden, false);

  // Upgraded querySelectorAll verifies delay preset buttons actually work
  const preset1500 = doc.querySelectorAll('.chip-btn[data-delay="1500"]')[0];
  assert.ok(preset1500);
  preset1500.click();
  await new Promise(r => setTimeout(r, 20));
  assert.equal(statusData.config.delayMs, 1500);
  assert.equal(preset1500.getAttribute('aria-pressed'), 'true');

  // Toggle pause
  doc.getElementById('btn-pause').click();
  await new Promise(r => setTimeout(r, 20));
  assert.equal(doc.getElementById('daemon-status').textContent, '监听已暂停');

  // Switch tab to logs & verify two-step clear-logs arming + log wording
  doc.getElementById('tab-logs').click();
  assert.equal(doc.getElementById('panel-logs').hidden, false);
  assert.equal(doc.getElementById('panel-apps').hidden, true);
  assert.match(doc.getElementById('history-list').textContent, /com\.example\.game/);
  assert.match(doc.getElementById('log-count').textContent, /^最近 2 条日志/);

  doc.getElementById('clear-logs').click();
  assert.equal(doc.getElementById('clear-hint').hidden, false);
  assert.ok(!calls.some(c => c[0] === 'clear-logs'));
  doc.getElementById('clear-logs').click();
  await new Promise(r => setTimeout(r, 20));
  assert.ok(calls.some(c => c[0] === 'clear-logs'));
  assert.equal(doc.getElementById('clear-hint').hidden, true);

  // Two-step reset-config guard
  doc.getElementById('btn-reset-config').click();
  assert.equal(doc.getElementById('reset-hint').hidden, false);
  assert.ok(!calls.some(c => c[0] === 'reset-config'));

  doc.getElementById('btn-reset-config').click();
  await new Promise(r => setTimeout(r, 20));
  assert.ok(calls.some(c => c[0] === 'reset-config'));

  ctrl.destroy();
});

test('MODE=whitelist + ALLOW_SYSTEM_APPS=true auto-reveals system apps, routes blacklist, supports card icons/options menu, and paginates >200 apps', async () => {
  const prevKsu = globalThis.ksu;
  globalThis.ksu = {
    pm() {
      return {
        version: () => 2,
        getPackagesInfo(json) {
          const pkgs = JSON.parse(json);
          return JSON.stringify(pkgs.map(p => ({ packageName: p, appLabel: p === 'com.tencent.mm' ? '微信' : `App:${p}`, versionName: '2.0', uid: 10200 })));
        },
      };
    },
  };

  try {
    const doc = createFakeDoc();
    const calls = [];
    const statusData = makeValidStatus({
      config: {
        mode: 'whitelist',
        delayMs: 800,
        skipActiveAudio: true,
        allowSystemApps: false,
        logLevel: 'info',
        purgeOnUninstall: false,
      },
      whitelist: ['com.tencent.mm', 'com.android.systemui'],
      blacklist: [],
    });
    const manyApps = Array.from({ length: 220 }, (_, i) => ({
      pkg: `com.example.pkg${String(i).padStart(3, '0')}`,
      thirdParty: true,
      whitelisted: false,
      blacklisted: false,
      coreProtected: false,
      defaultLauncher: false,
      activeIme: false,
      target: true,
    }));
    const appsData = {
      ok: true,
      mode: 'whitelist',
      apps: [
        {
          pkg: 'com.tencent.mm',
          thirdParty: true,
          whitelisted: true,
          blacklisted: false,
          coreProtected: false,
          defaultLauncher: false,
          activeIme: false,
          target: false,
        },
        {
          pkg: 'com.vendor.sysbloat',
          thirdParty: false,
          whitelisted: false,
          blacklisted: false,
          coreProtected: false,
          defaultLauncher: false,
          activeIme: false,
          target: false,
        },
        {
          pkg: 'com.android.systemui',
          thirdParty: false,
          whitelisted: true,
          blacklisted: false,
          coreProtected: true,
          defaultLauncher: false,
          activeIme: false,
          target: false,
        },
        ...manyApps,
      ],
    };

    let failApps = false;
    const api = async (cmd, ...args) => {
      calls.push([cmd, ...args]);
      if (cmd === 'status') return structuredClone(statusData);
      if (cmd === 'apps') {
        if (failApps) throw new Error('apps timeout');
        return structuredClone(appsData);
      }
      if (cmd === 'set-config' && args[0] === 'ALLOW_SYSTEM_APPS') {
        statusData.config.allowSystemApps = args[1] === 'true';
        return { ok: true, message: 'updated' };
      }
      if (cmd === 'list-toggle' || cmd === 'list-add') {
        const [listName, pkg] = args;
        const listArr = listName === 'whitelist' ? statusData.whitelist : statusData.blacklist;
        const appObj = appsData.apps.find(a => a.pkg === pkg);
        if (cmd === 'list-add' || !listArr.includes(pkg)) {
          if (!listArr.includes(pkg)) listArr.push(pkg);
          if (appObj) appObj[listName === 'whitelist' ? 'whitelisted' : 'blacklisted'] = true;
        } else {
          statusData[listName] = listArr.filter(p => p !== pkg);
          if (appObj) appObj[listName === 'whitelist' ? 'whitelisted' : 'blacklisted'] = false;
        }
        return { ok: true, message: 'ok' };
      }
      if (cmd === 'list-remove') {
        const [listName, pkg] = args;
        statusData[listName] = statusData[listName].filter(p => p !== pkg);
        const appObj = appsData.apps.find(a => a.pkg === pkg);
        if (appObj) appObj[listName === 'whitelist' ? 'whitelisted' : 'blacklisted'] = false;
        return { ok: true, message: 'removed' };
      }
      if (cmd === 'reset-config') {
        statusData.config.allowSystemApps = false;
        return { ok: true, message: 'reset' };
      }
      return { ok: true, message: 'ok' };
    };

    const ctrl = mountApp(doc, api, { autoPollMs: 0, showSystemApps: false });
    await new Promise(r => setTimeout(r, 25));

    // Initial pagination caps at 200 (from 221 third-party apps since showSystemApps starts false)
    assert.equal(doc.getElementById('apps-list').querySelectorAll('.switch').length, 200);
    assert.equal(doc.getElementById('apps-scope-bar').hidden, false);

    // Turning ALLOW_SYSTEM_APPS ON from quick-config automatically reveals hidden system apps and syncs Tab 3
    doc.getElementById('quick-switch-allow-system').click();
    await new Promise(r => setTimeout(r, 25));
    assert.equal(statusData.config.allowSystemApps, true);
    assert.equal(doc.getElementById('switch-allow-system').getAttribute('aria-checked'), 'true');
    assert.equal(doc.getElementById('toggle-show-system').getAttribute('aria-pressed'), 'true');
    assert.equal(doc.getElementById('apps-scope-bar').hidden, true);

    const loadMoreBtn = doc.getElementById('apps-load-more');
    assert.ok(loadMoreBtn);
    loadMoreBtn.click();
    assert.equal(doc.getElementById('apps-list').querySelectorAll('.switch').length, 223);

    // BakaSU-style card renders icon image (ksu://icon/...), monogram fallback, and compact .app-tag pills
    const firstCard = doc.getElementById('apps-list').querySelectorAll('.app-card')[0];
    const iconImg = firstCard.querySelectorAll('.app-icon-img')[0];
    assert.ok(iconImg);
    assert.equal(iconImg.src, 'ksu://icon/com.tencent.mm');
    assert.ok(firstCard.querySelectorAll('.app-tag').length >= 2);

    // Non-protected system app switch routes to blacklist in whitelist mode
    const sysSwitch = doc.querySelectorAll('.switch[data-pkg="com.vendor.sysbloat"]')[0];
    assert.ok(sysSwitch);
    assert.equal(sysSwitch.dataset.listKey, 'blacklist');
    assert.equal(sysSwitch.disabled, false);
    sysSwitch.click();
    await new Promise(r => setTimeout(r, 25));
    assert.ok(calls.some(c => c[0] === 'list-add' && c[1] === 'blacklist' && c[2] === 'com.vendor.sysbloat'));
    assert.ok(statusData.blacklist.includes('com.vendor.sysbloat'));

    // Trapped core-protected item already in whitelist.txt remains removable via list-remove
    const trappedSwitch = doc.querySelectorAll('.switch[data-pkg="com.android.systemui"]')[0];
    assert.ok(trappedSwitch);
    assert.equal(trappedSwitch.disabled, false);
    assert.equal(trappedSwitch.dataset.actionMode, 'remove');
    trappedSwitch.click();
    await new Promise(r => setTimeout(r, 25));
    assert.ok(calls.some(c => c[0] === 'list-remove' && c[1] === 'whitelist' && c[2] === 'com.android.systemui'));

    // Overflow options menu: sort by package name reversed, expand manual pkg box, and dismiss on outside click
    doc.getElementById('btn-apps-menu').click();
    assert.equal(doc.getElementById('apps-options-menu').hidden, false);
    doc.querySelectorAll('[data-sort-option="pkg"]')[0].click();
    doc.getElementById('menu-reverse-order').click();
    assert.equal(doc.getElementById('apps-list').querySelectorAll('.app-card')[0].dataset.pkg, 'com.vendor.sysbloat');
    doc.getElementById('menu-toggle-manual').click();
    assert.equal(doc.getElementById('manual-pkg-wrap').hidden, false);
    assert.equal(doc.getElementById('apps-options-menu').hidden, true);

    // Manual add rejects core-protected & active launcher/IME while preserving input
    doc.getElementById('manual-pkg-input').value = 'io.github.a13e300.ksuwebui';
    doc.getElementById('manual-pkg-form').dispatchEvent({ type: 'submit' });
    await new Promise(r => setTimeout(r, 15));
    assert.equal(doc.getElementById('manual-pkg-input').value, 'io.github.a13e300.ksuwebui');
    assert.ok(!calls.some(c => c[0] === 'list-add' && c[2] === 'io.github.a13e300.ksuwebui'));

    // Manual add explicitly targeting blacklist works in whitelist mode
    doc.getElementById('manual-pkg-list').value = 'blacklist';
    doc.getElementById('manual-pkg-input').value = 'com.vendor.extra';
    doc.getElementById('manual-pkg-form').dispatchEvent({ type: 'submit' });
    await new Promise(r => setTimeout(r, 25));
    assert.ok(calls.some(c => c[0] === 'list-add' && c[1] === 'blacklist' && c[2] === 'com.vendor.extra'));
    assert.equal(doc.getElementById('manual-pkg-input').value, '');

    // Even if apps query fails on reset-config, reconcileAppsWithStatus keeps system switches aligned with status
    failApps = true;
    doc.getElementById('btn-reset-config').click();
    doc.getElementById('btn-reset-config').click();
    await new Promise(r => setTimeout(r, 25));
    const afterReset = reconcileAppsWithStatus(appsData, statusData);
    const sysAfter = afterReset.find(a => a.pkg === 'com.vendor.sysbloat');
    assert.equal(sysAfter.target, false);

    ctrl.destroy();
  } finally {
    if (prevKsu === undefined) delete globalThis.ksu;
    else globalThis.ksu = prevKsu;
  }
});

test('disabled/stopped daemon guards, visibilitychange resync, and matchMedia theme updates work cleanly', async () => {
  const prevWindow = globalThis.window;
  let mediaDark = false;
  let mediaHandler = null;
  globalThis.window = {
    matchMedia(q) {
      return {
        get matches() {
          return q.includes('dark') ? mediaDark : !mediaDark;
        },
        addEventListener(ev, fn) { if (ev === 'change') mediaHandler = fn; },
        removeEventListener() { mediaHandler = null; },
      };
    },
  };

  try {
    const doc = createFakeDoc();
    let statusCalls = 0;
    const statusData = makeValidStatus({
      daemon: { running: false, pid: 0, paused: false, disabled: true },
    });

    const api = async cmd => {
      if (cmd === 'status') {
        statusCalls += 1;
        return structuredClone(statusData);
      }
      if (cmd === 'apps') return makeValidApps();
      return { ok: true, message: 'ok' };
    };

    const ctrl = mountApp(doc, api, { autoPollMs: 5000 });
    await new Promise(r => setTimeout(r, 25));

    // When disabled, start/pause/restart are all disabled
    assert.equal(doc.getElementById('btn-start').hidden, true);
    assert.equal(doc.getElementById('btn-start').disabled, true);
    assert.equal(doc.getElementById('btn-pause').disabled, true);
    assert.equal(doc.getElementById('btn-restart-daemon').disabled, true);

    // System dark mode change event updates theme polarity live
    assert.equal(doc.documentElement.dataset.theme, 'light');
    mediaDark = true;
    mediaHandler();
    assert.equal(doc.documentElement.dataset.theme, 'dark');

    // visibilitychange to hidden -> visible triggers immediate resync
    const before = statusCalls;
    doc.visibilityState = 'hidden';
    doc.dispatchDocEvent('visibilitychange');
    doc.visibilityState = 'visible';
    doc.dispatchDocEvent('visibilitychange');
    await new Promise(r => setTimeout(r, 20));
    assert.ok(statusCalls > before);

    ctrl.destroy();
    assert.equal(mediaHandler, null);
  } finally {
    if (prevWindow === undefined) delete globalThis.window;
    else globalThis.window = prevWindow;
  }
});

async function waitForUi(predicate, message) {
  const deadline = Date.now() + 1500;
  while (!predicate()) {
    if (Date.now() >= deadline) throw new Error(message || 'UI did not settle');
    await new Promise(resolve => setTimeout(resolve, 2));
  }
}

test('late successful writes remain idempotent when the user retries stale list and pause controls', async () => {
  const doc = createFakeDoc();
  const status = makeValidStatus({ whitelist: [] });
  const apps = makeValidApps();
  const mutations = [];
  let nextDelay = null;
  let releasePending = () => {};
  const deferNext = command => {
    let started;
    const entered = new Promise(resolve => { started = resolve; });
    const gate = new Promise(resolve => { releasePending = resolve; });
    nextDelay = { command, gate, started };
    return { entered, release: releasePending };
  };
  const api = createApiClient(async shell => {
    const [command, ...args] = shell.split(' ').slice(2);
    if (command === 'status') return { errno: 0, stdout: JSON.stringify(status) };
    if (command === 'apps') return { errno: 0, stdout: JSON.stringify(apps) };
    mutations.push([command, ...args]);
    if (command === 'list-add' || command === 'list-remove') {
      const [list, pkg] = args;
      status[list] = status[list].filter(value => value !== pkg);
      if (command === 'list-add') status[list].push(pkg);
    } else if (command === 'set-paused') {
      status.daemon.paused = args[0] === 'true';
    } else {
      throw new Error(`Unexpected mutation: ${command}`);
    }
    const delayed = nextDelay;
    if (delayed?.command === command) {
      nextDelay = null;
      delayed.started();
      await delayed.gate;
    }
    return { errno: 0, stdout: JSON.stringify({ ok: true }) };
  }, () => true, { timeoutMs: 40 });
  const ui = mountApp(doc, api, { autoPollMs: 0 });
  const getSwitch = () => doc.querySelectorAll('.switch[data-pkg="com.example.game"]')[0];
  try {
    await waitForUi(() => getSwitch() && !getSwitch().disabled);
    for (const command of ['list-add', 'list-remove', 'set-paused']) {
      const pending = deferNext(command);
      const button = command === 'set-paused' ? doc.getElementById('btn-pause') : getSwitch();
      const before = mutations.length;
      button.click();
      await pending.entered;
      await waitForUi(() => !button.disabled && /超时/.test(doc.getElementById('error-banner').textContent));
      button.click();
      // The timed-out executor is still serialized, even though the UI can retry.
      assert.equal(mutations.length, before + 1);
      pending.release();
      await waitForUi(() => mutations.length === before + 2 && !doc.getElementById('refresh').disabled);
      assert.equal(mutations[before][0], command);
      assert.deepEqual(mutations[before + 1], mutations[before]);
      if (command === 'set-paused') {
        assert.equal(status.daemon.paused, true);
        assert.equal(doc.getElementById('daemon-status').textContent, '监听已暂停');
      } else {
        const selected = command === 'list-add';
        assert.equal(status.whitelist.includes('com.example.game'), selected);
        assert.equal(getSwitch().getAttribute('aria-checked'), String(selected));
      }
    }
  } finally {
    releasePending();
    ui.destroy();
  }
});

test('explicit refresh updates package metadata while ordinary list edits reuse and prune the cache', async () => {
  const previousKsu = globalThis.ksu;
  const doc = createFakeDoc();
  const status = makeValidStatus({ whitelist: [] });
  const apps = makeValidApps();
  const queried = [];
  let version = '1';
  globalThis.ksu = {
    getPackagesInfo(json) {
      const packages = JSON.parse(json);
      queried.push(...packages);
      return JSON.stringify(packages.map(packageName => ({
        packageName, appLabel: `Label ${version}`, versionName: version, uid: 10000 + Number(version),
      })));
    },
  };
  const api = async (command, ...args) => {
    if (command === 'status') return structuredClone(status);
    if (command === 'apps') return structuredClone(apps);
    if (command === 'list-add') status[args[0]].push(args[1]);
    return { ok: true };
  };
  const ui = mountApp(doc, api, { autoPollMs: 0 });
  const gameSwitch = () => doc.querySelectorAll('.switch[data-pkg="com.example.game"]')[0];
  const cardFor = pkg => doc.getElementById('apps-list').querySelectorAll('.app-card').find(card => card.dataset.pkg === pkg);
  try {
    await waitForUi(() => !doc.getElementById('refresh').disabled && cardFor('com.example.game')?.textContent.includes('Label 1'));
    const initialQueries = queried.length;
    gameSwitch().click();
    await waitForUi(() => !doc.getElementById('refresh').disabled && gameSwitch().getAttribute('aria-checked') === 'true');
    assert.equal(queried.length, initialQueries);

    version = '2';
    doc.getElementById('reload-apps').click();
    await waitForUi(() => !doc.getElementById('refresh').disabled && cardFor('com.example.game')?.textContent.includes('Label 2'));
    assert.equal(queried.length, initialQueries * 2);
    assert.match(cardFor('com.example.game').textContent, /v2.*UID 10002/);

    version = '3';
    doc.getElementById('refresh').click();
    await waitForUi(() => !doc.getElementById('refresh').disabled && cardFor('com.example.game')?.textContent.includes('Label 3'));
    assert.equal(queried.length, initialQueries * 3);

    const removed = apps.apps.find(app => app.pkg === 'com.tencent.mm');
    apps.apps = apps.apps.filter(app => app !== removed);
    await ui.syncStatus({ withApps: true });
    assert.equal(cardFor('com.tencent.mm'), undefined);
    const beforeReturn = queried.length;
    version = '4';
    apps.apps.push(removed);
    await ui.syncStatus({ withApps: true });
    await waitForUi(() => cardFor('com.tencent.mm')?.textContent.includes('Label 4'));
    assert.equal(queried.length, beforeReturn + 1);
    assert.match(cardFor('com.example.game').textContent, /Label 3/);
  } finally {
    ui.destroy();
    if (previousKsu === undefined) delete globalThis.ksu;
    else globalThis.ksu = previousKsu;
  }
});
