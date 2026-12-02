import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildCommand,
  getConfigRevision,
  validateConfigSnapshot,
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
  const data = {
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
  data.config = {
    mode: 'whitelist', delayMs: 800, skipActiveAudio: true,
    allowSystemApps: false, purgeOnUninstall: false, logLevel: 'info',
    ...overrides.config,
  };
  data.configRevision = overrides.configRevision ?? getConfigRevision(data.config);
  return data;
}

function saveMockConfig(status, config) {
  const configRevision = getConfigRevision(config);
  const changed = configRevision !== status.configRevision;
  status.config = structuredClone(config);
  status.configRevision = configRevision;
  return { ok: true, changed, configRevision, config: structuredClone(config) };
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
  assert.match(results[0].reason.message, /响应超时.*后台执行尚未确认结束.*本页未应用的配置会保留/);
  assert.match(results[1].reason.message, /等待超时.*本次操作未执行.*本页未应用的配置会保留/);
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
  reg('button', 'apply-config');
  reg('button', 'refresh-config');
  reg('button', 'cancel-config-refresh');
  reg('strong', 'config-draft-state');
  reg('p', 'config-draft-hint');
  reg('p', 'config-action-message');
  reg('p', 'config-refresh-hint');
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

test('mountApp end-to-end renders status/apps and handles pause, list toggle, and default staging', async () => {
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
    if (cmd === 'apply-config') return saveMockConfig(statusData, args[1]);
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

  // Quick-config edits a shared draft; only the common apply button writes.
  doc.getElementById('quick-delay-input').value = '1200';
  doc.getElementById('quick-delay-form').dispatchEvent({ type: 'submit' });
  assert.equal(statusData.config.delayMs, 800);
  doc.getElementById('apply-config').click();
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
  assert.equal(statusData.config.delayMs, 1200);
  doc.getElementById('apply-config').click();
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

  // Defaults are also staged; no reset-config command is emitted.
  doc.getElementById('btn-reset-config').click();
  assert.equal(statusData.config.delayMs, 1500);
  assert.equal(doc.getElementById('delay-input').value, '800');
  assert.ok(!calls.some(c => c[0] === 'reset-config'));
  doc.getElementById('apply-config').click();
  await new Promise(r => setTimeout(r, 20));
  assert.equal(statusData.config.delayMs, 800);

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
      if (cmd === 'apply-config') return saveMockConfig(statusData, args[1]);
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

    // Applying ALLOW_SYSTEM_APPS from its shared draft reveals system apps and syncs Tab 3
    doc.getElementById('quick-switch-allow-system').click();
    assert.equal(statusData.config.allowSystemApps, false);
    doc.getElementById('apply-config').click();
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

    // Even if the apps read fails after applying defaults, cached rows use the saved status
    failApps = true;
    doc.getElementById('btn-reset-config').click();
    assert.equal(statusData.config.allowSystemApps, true);
    doc.getElementById('apply-config').click();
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

test('apply-config uses seven canonical arguments and validates successful and conflict snapshots', async () => {
  const initial = makeValidStatus();
  const desired = { ...initial.config, mode: 'blacklist', delayMs: 1500, purgeOnUninstall: true };
  const command = buildCommand('apply-config', [initial.configRevision, desired]);
  assert.deepEqual(command.split(' ').slice(3), [
    initial.configRevision, 'blacklist', '1500', 'true', 'false', 'true', 'info',
  ]);
  for (const config of [
    { ...desired, delayMs: '1500' }, { ...desired, delayMs: 99 },
    { ...desired, delayMs: 30001 }, { ...desired, skipActiveAudio: 'true' },
    { ...desired, mode: 'blacklist extra' }, { ...desired, logLevel: 'trace' },
    { ...desired, unexpected: true },
  ]) assert.throws(() => buildCommand('apply-config', [initial.configRevision, config]));
  for (const revision of [
    `${initial.configRevision} extra`, initial.configRevision.replace(':800:', ':0800:'),
    initial.configRevision.replace(':800:', ':800.0:'), initial.configRevision.replace('v1:', 'v2:'),
  ]) assert.throws(() => buildCommand('apply-config', [revision, desired]));
  assert.throws(() => validateStatus({ ...initial, configRevision: undefined }));
  assert.throws(() => validateConfigSnapshot({ config: desired, configRevision: initial.configRevision }));

  const snapshot = { config: desired, configRevision: getConfigRevision(desired) };
  let response = { ok: true, changed: true, ...snapshot };
  const client = createApiClient(async () => ({ errno: response.ok ? 0 : 1, stdout: JSON.stringify(response) }), () => true);
  assert.deepEqual(await client('apply-config', initial.configRevision, desired), response);
  response = { ok: false, code: 'CONFIG_CONFLICT', message: '设备配置已变化', ...snapshot };
  await assert.rejects(() => client('apply-config', initial.configRevision, desired), error => {
    assert.equal(error.code, 'CONFIG_CONFLICT');
    assert.deepEqual(error.config, desired);
    assert.equal(error.configRevision, snapshot.configRevision);
    return true;
  });
  response = { ...response, configRevision: initial.configRevision };
  await assert.rejects(() => client('apply-config', initial.configRevision, desired), error => {
    assert.equal(error.code, 'CONFIG_CONFLICT');
    assert.equal(error.config, undefined);
    assert.equal(error.configRevision, undefined);
    return true;
  });
  response = { ok: true, changed: true, ...snapshot, configRevision: initial.configRevision };
  await assert.rejects(() => client('apply-config', initial.configRevision, desired), /不一致/);
});

function deferred() {
  let resolve; let reject;
  const promise = new Promise((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

function setDraftInput(doc, id, value) {
  const input = doc.getElementById(id);
  input.value = value;
  input.dispatchEvent({ type: 'input' });
}

async function mountDraftFixture(options = {}) {
  const fixture = {
    doc: createFakeDoc(), status: makeValidStatus(options.status || {}), apps: makeValidApps(), calls: [],
    onStatus: null, onApply: null, onApps: null,
  };
  const api = async (command, ...args) => {
    fixture.calls.push([command, ...args]);
    if (command === 'status') return fixture.onStatus ? fixture.onStatus() : structuredClone(fixture.status);
    if (command === 'apps') return fixture.onApps ? fixture.onApps() : structuredClone(fixture.apps);
    if (command === 'apply-config') {
      return fixture.onApply ? fixture.onApply(...args) : saveMockConfig(fixture.status, args[1]);
    }
    throw new Error(`Unexpected command ${command}`);
  };
  fixture.ui = mountApp(fixture.doc, api, { autoPollMs: 0, ...options });
  await waitForUi(() => !fixture.doc.getElementById('refresh').disabled
    && fixture.doc.getElementById('delay-input').value === String(fixture.status.config.delayMs));
  return fixture;
}

function mutations(calls) {
  return calls.filter(([command]) => command !== 'status' && command !== 'apps');
}

test('six shared config drafts edit immediately with zero writes and apply once while saved list routing stays unchanged', async () => {
  const f = await mountDraftFixture();
  const { doc, ui, status, calls } = f;
  const gate = deferred();
  try {
    const baseline = status.configRevision;
    const modeButtons = doc.querySelectorAll('.mode-seg-btn[data-mode-option="blacklist"]');
    modeButtons[0].click();
    setDraftInput(doc, 'quick-delay-input', '1200');
    doc.getElementById('quick-switch-skip-audio').click();
    doc.getElementById('quick-switch-allow-system').click();
    doc.getElementById('switch-purge-uninstall').click();
    doc.querySelectorAll('.log-level-chip[data-log-level="debug"]')[0].click();
    assert.equal(mutations(calls).length, 0);
    assert.match(doc.getElementById('config-draft-state').textContent, /6 项未应用/);
    assert.equal(doc.getElementById('delay-input').value, '1200');
    assert.ok(modeButtons.every(button => button.getAttribute('aria-pressed') === 'true'));
    assert.equal(doc.getElementById('switch-skip-audio').getAttribute('aria-checked'), 'false');
    assert.equal(status.config.mode, 'whitelist');
    assert.match(doc.getElementById('active-mode-foot').textContent, /白名单放行/);
    assert.equal(doc.querySelectorAll('.switch[data-pkg="com.example.game"]')[0].dataset.listKey, 'whitelist');
    f.onApply = async (revision, config) => {
      assert.equal(revision, baseline);
      await gate.promise;
      return saveMockConfig(status, config);
    };
    doc.getElementById('apply-config').click();
    doc.getElementById('apply-config').click();
    assert.equal(mutations(calls).length, 1);
    assert.equal(doc.getElementById('delay-input').disabled, true);
    assert.equal(doc.getElementById('quick-switch-skip-audio').disabled, true);
    assert.equal(doc.getElementById('apply-config').disabled, true);
    gate.resolve();
    await waitForUi(() => /配置已保存/.test(doc.getElementById('config-action-message').textContent)
      && !doc.getElementById('delay-input').disabled);
    assert.deepEqual(status.config, {
      mode: 'blacklist', delayMs: 1200, skipActiveAudio: false,
      allowSystemApps: true, purgeOnUninstall: true, logLevel: 'debug',
    });
    assert.equal(mutations(calls).length, 1);
    assert.equal(doc.getElementById('apply-config').disabled, true);
    assert.match(doc.getElementById('config-draft-state').textContent, /与设备一致/);
  } finally { gate.resolve(); ui.destroy(); }
});

test('rapid draft toggles return to baseline without writes and invalid delay text survives redraws', async () => {
  const f = await mountDraftFixture();
  const { doc, ui, calls } = f;
  try {
    for (let i = 0; i < 12; i += 1) doc.getElementById('quick-switch-skip-audio').click();
    doc.querySelectorAll('.mode-seg-btn[data-mode-option="blacklist"]')[0].click();
    doc.querySelectorAll('.mode-seg-btn[data-mode-option="whitelist"]')[1].click();
    setDraftInput(doc, 'delay-input', '1200');
    setDraftInput(doc, 'quick-delay-input', '800');
    assert.equal(mutations(calls).length, 0);
    assert.equal(doc.getElementById('apply-config').disabled, true);
    assert.match(doc.getElementById('config-draft-state').textContent, /与设备一致/);
    setDraftInput(doc, 'quick-delay-input', '');
    await ui.syncStatus({ silent: true });
    doc.getElementById('tab-policy').click();
    doc.getElementById('btn-theme').click();
    assert.equal(doc.getElementById('quick-delay-input').value, '');
    assert.equal(doc.getElementById('delay-input').value, '');
    assert.equal(doc.getElementById('apply-config').disabled, true);
    assert.match(doc.getElementById('config-draft-hint').textContent, /100–30000/);
    setDraftInput(doc, 'delay-input', '800');
    assert.match(doc.getElementById('config-draft-state').textContent, /与设备一致/);
  } finally { ui.destroy(); }
});

test('background polling and visibility reads preserve dirty values and their original base revision', async () => {
  const f = await mountDraftFixture({ autoPollMs: 15 });
  const { doc, ui, status, calls } = f;
  try {
    const baseline = status.configRevision;
    setDraftInput(doc, 'delay-input', '1400');
    saveMockConfig(status, { ...status.config, delayMs: 900 });
    const reads = calls.filter(([command]) => command === 'status').length;
    await waitForUi(() => calls.filter(([command]) => command === 'status').length > reads);
    doc.visibilityState = 'hidden'; doc.dispatchDocEvent('visibilitychange');
    doc.visibilityState = 'visible'; doc.dispatchDocEvent('visibilitychange');
    await waitForUi(() => !doc.getElementById('refresh').disabled);
    assert.equal(doc.getElementById('delay-input').value, '1400');
    assert.equal(doc.getElementById('quick-delay-input').value, '1400');
    assert.equal(doc.getElementById('delay-input').disabled, false);
    f.onApply = async revision => {
      assert.equal(revision, baseline);
      const error = new Error('设备配置已变化');
      error.code = 'CONFIG_CONFLICT';
      Object.assign(error, { config: status.config, configRevision: status.configRevision });
      throw error;
    };
    doc.getElementById('apply-config').click();
    await waitForUi(() => /设备配置已变化/.test(doc.getElementById('config-action-message').textContent));
    assert.equal(doc.getElementById('delay-input').value, '1400');
    assert.equal(doc.getElementById('apply-config').disabled, true);
    await ui.syncStatus({ silent: true });
    assert.equal(doc.getElementById('delay-input').value, '1400');
    assert.equal(mutations(calls).length, 1);
  } finally { ui.destroy(); }
});

test('explicit refresh requires cancellable confirmation and only successful reads replace a draft', async () => {
  const f = await mountDraftFixture({ refreshConfirmMs: 25 });
  const { doc, ui, status, calls } = f;
  try {
    setDraftInput(doc, 'delay-input', '1200');
    const initialReads = calls.length;
    doc.getElementById('refresh-config').click();
    assert.equal(doc.getElementById('config-refresh-hint').hidden, false);
    assert.equal(calls.length, initialReads);
    doc.getElementById('cancel-config-refresh').click();
    assert.equal(doc.getElementById('config-refresh-hint').hidden, true);
    assert.equal(doc.getElementById('delay-input').value, '1200');
    doc.getElementById('refresh').click();
    await waitForUi(() => doc.getElementById('config-refresh-hint').hidden);
    assert.equal(calls.length, initialReads);
    f.onStatus = async () => { throw new Error('读取设备失败'); };
    doc.getElementById('refresh-config').click();
    doc.getElementById('refresh-config').click();
    await waitForUi(() => /刷新失败/.test(doc.getElementById('config-action-message').textContent));
    assert.equal(doc.getElementById('delay-input').value, '1200');
    assert.equal(doc.getElementById('apply-config').disabled, false);
    f.onStatus = null;
    saveMockConfig(status, { ...status.config, delayMs: 900 });
    doc.getElementById('refresh-config').click();
    doc.getElementById('refresh-config').click();
    await waitForUi(() => doc.getElementById('delay-input').value === '900');
    assert.equal(doc.getElementById('apply-config').disabled, true);
    assert.match(doc.getElementById('config-draft-state').textContent, /与设备一致/);
    assert.equal(mutations(calls).length, 0);
  } finally { ui.destroy(); }
});

test('new edits during a confirmed refresh survive its read while ordinary read activity leaves editors enabled', async () => {
  const f = await mountDraftFixture();
  const { doc, ui, status } = f;
  const gate = deferred();
  try {
    setDraftInput(doc, 'delay-input', '1200');
    f.onStatus = () => gate.promise;
    doc.getElementById('refresh-config').click();
    doc.getElementById('refresh-config').click();
    assert.equal(doc.getElementById('delay-input').disabled, false);
    setDraftInput(doc, 'quick-delay-input', '1500');
    gate.resolve(structuredClone(status));
    await waitForUi(() => /新编辑已保留/.test(doc.getElementById('config-action-message').textContent));
    assert.equal(doc.getElementById('delay-input').value, '1500');
    assert.match(doc.getElementById('config-draft-state').textContent, /1 项未应用/);
  } finally { gate.resolve(structuredClone(status)); ui.destroy(); }
});

test('lock or write failure preserves all six draft fields and defaults only stage until apply', async () => {
  const f = await mountDraftFixture({ status: { config: {
    mode: 'blacklist', delayMs: 1500, skipActiveAudio: false,
    allowSystemApps: true, purgeOnUninstall: true, logLevel: 'debug',
  } } });
  const { doc, ui, status, calls } = f;
  try {
    const oldConfig = structuredClone(status.config);
    const oldLists = [status.whitelist.slice(), status.blacklist.slice()];
    doc.getElementById('btn-reset-config').click();
    assert.equal(mutations(calls).length, 0);
    assert.deepEqual(status.config, oldConfig);
    assert.match(doc.getElementById('config-draft-state').textContent, /6 项未应用/);
    for (const code of ['LOCK_BUSY', 'CONFIG_WRITE_FAILED']) {
      f.onApply = async () => { const error = new Error(`backend ${code}`); error.code = code; throw error; };
      doc.getElementById('apply-config').click();
      const expectedNotice = code === 'LOCK_BUSY'
        ? '模块正在处理其他操作，更改已保留。请稍后重新应用。' : `backend ${code}`;
      await waitForUi(() => doc.getElementById('config-action-message').textContent.includes(expectedNotice));
      if (code === 'LOCK_BUSY') {
        assert.equal(doc.getElementById('config-action-message').textContent, expectedNotice);
      }
      assert.equal(doc.getElementById('delay-input').value, '800');
      assert.equal(doc.getElementById('switch-skip-audio').getAttribute('aria-checked'), 'true');
      assert.match(doc.getElementById('config-draft-state').textContent, /6 项未应用/);
      assert.equal(doc.getElementById('apply-config').disabled, false);
      assert.deepEqual(status.config, oldConfig);
    }
    f.onApply = null;
    doc.getElementById('apply-config').click();
    await waitForUi(() => /配置已保存/.test(doc.getElementById('config-action-message').textContent));
    assert.deepEqual(status.config, makeValidStatus().config);
    assert.deepEqual([status.whitelist, status.blacklist], oldLists);
    assert.ok(!calls.some(([command]) => command === 'reset-config' || command === 'set-config'));
  } finally { ui.destroy(); }
});

test('a confirmed save unlocks editing before optional slow apps reads and survives a later status failure', async () => {
  const f = await mountDraftFixture();
  const { doc, ui } = f;
  const gate = deferred();
  try {
    doc.querySelectorAll('.mode-seg-btn[data-mode-option="blacklist"]')[0].click();
    f.onStatus = async () => { throw new Error('后续状态读取失败'); };
    f.onApps = () => gate.promise;
    doc.getElementById('apply-config').click();
    await waitForUi(() => /后续状态读取失败/.test(doc.getElementById('error-banner').textContent));
    assert.match(doc.getElementById('config-action-message').textContent, /配置已保存/);
    assert.equal(doc.getElementById('delay-input').disabled, false);
    assert.equal(doc.getElementById('quick-switch-skip-audio').disabled, false);
    assert.equal(doc.getElementById('apply-config').disabled, true);
    setDraftInput(doc, 'delay-input', '1400');
    assert.equal(doc.getElementById('apply-config').disabled, false);
    gate.resolve(structuredClone(f.apps));
    await waitForUi(() => !doc.getElementById('refresh').disabled);
    assert.equal(doc.getElementById('delay-input').value, '1400');
  } finally { gate.resolve(structuredClone(f.apps)); ui.destroy(); }
});

test('a real bridge timeout retains the draft and a same-target retry stays FIFO and idempotent', async () => {
  const doc = createFakeDoc();
  const status = makeValidStatus();
  const apps = makeValidApps();
  const gate = deferred();
  const entered = deferred();
  const writes = [];
  let active = 0; let maxConcurrent = 0;
  const client = createApiClient(async shell => {
    active += 1; maxConcurrent = Math.max(maxConcurrent, active);
    try {
      const [command, ...args] = shell.split(' ').slice(2);
      if (command === 'status') return { errno: 0, stdout: JSON.stringify(status) };
      if (command === 'apps') return { errno: 0, stdout: JSON.stringify(apps) };
      assert.equal(command, 'apply-config');
      writes.push(args);
      const config = {
        mode: args[1], delayMs: Number(args[2]), skipActiveAudio: args[3] === 'true',
        allowSystemApps: args[4] === 'true', purgeOnUninstall: args[5] === 'true', logLevel: args[6],
      };
      // Model the backend's desired-state equality check before revision CAS.
      if (getConfigRevision(config) !== status.configRevision && args[0] !== status.configRevision) {
        return { errno: 1, stdout: JSON.stringify({ ok: false, code: 'CONFIG_CONFLICT', message: '设备配置已变化' }) };
      }
      const response = saveMockConfig(status, config);
      if (writes.length === 1) { entered.resolve(); await gate.promise; }
      return { errno: 0, stdout: JSON.stringify(response) };
    } finally { active -= 1; }
  }, () => true, { timeoutMs: 40 });
  const ui = mountApp(doc, client, { autoPollMs: 0 });
  try {
    await waitForUi(() => !doc.getElementById('refresh').disabled && doc.getElementById('delay-input').value === '800');
    setDraftInput(doc, 'delay-input', '1400');
    doc.getElementById('apply-config').click();
    await entered.promise;
    await waitForUi(() => /超时/.test(doc.getElementById('config-action-message').textContent));
    assert.equal(doc.getElementById('delay-input').value, '1400');
    assert.match(doc.getElementById('config-draft-state').textContent, /1 项未应用/);
    assert.equal(doc.getElementById('apply-config').disabled, false);
    doc.getElementById('apply-config').click();
    assert.equal(writes.length, 1);
    gate.resolve();
    await waitForUi(() => /配置已与设备一致/.test(doc.getElementById('config-action-message').textContent));
    assert.equal(writes.length, 2);
    assert.deepEqual(writes[1], writes[0]);
    assert.equal(maxConcurrent, 1);
    assert.equal(status.config.delayMs, 1400);
    assert.equal(doc.getElementById('apply-config').disabled, true);
  } finally { gate.resolve(); ui.destroy(); }
});

test('an older status response cannot overwrite a newer confirmed configuration save', async () => {
  const f = await mountDraftFixture();
  const { doc, ui, status } = f;
  const gate = deferred();
  try {
    const oldStatus = structuredClone(status);
    f.onStatus = () => gate.promise;
    const read = ui.syncStatus({ silent: true });
    assert.equal(doc.getElementById('delay-input').disabled, false);
    setDraftInput(doc, 'delay-input', '1700');
    assert.equal(doc.getElementById('apply-config').disabled, false);
    doc.getElementById('apply-config').click();
    await waitForUi(() => /配置已保存/.test(doc.getElementById('config-action-message').textContent));
    gate.resolve(oldStatus);
    await read;
    assert.equal(doc.getElementById('delay-input').value, '1700');
    assert.match(doc.getElementById('daemon-message').textContent, /1700ms/);
    assert.match(doc.getElementById('config-draft-state').textContent, /与设备一致/);
    assert.equal(doc.getElementById('apply-config').disabled, true);
  } finally { gate.resolve(structuredClone(status)); ui.destroy(); }
});
