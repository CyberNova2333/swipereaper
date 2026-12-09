import {
  CONFIG_KEYS,
  validateConfig,
  validateConfigSnapshot,
  validateLists,
  validateListsSnapshot,
  isCoreProtectedPackage,
  isValidPackageName,
  yieldToUi,
} from './contract.mjs';

const LOG_ALERT_RE = /(error|fail|failed|timeout|warn|警告|失败|异常|超时)/i;
const LOG_ERROR_RE = /(error|fail|failed|失败|异常)/i;
const LOG_WARN_RE = /(warn|timeout|reconnect|警告|超时|重连)/i;
const THEME_STORAGE_KEY = 'swipereaper_ui_theme';
const SHOW_SYSTEM_STORAGE_KEY = 'swipereaper_show_system_apps';
const VALID_THEME_PREFS = new Set(['auto', 'light', 'dark']);
const VALID_SORT_MODES = new Set(['selected', 'name', 'pkg']);
const PAGE_SIZE = 200;

function hslToRgb(h, s, l) {
  const hue = ((h % 360) + 360) % 360;
  const sat = Math.max(0, Math.min(1, s));
  const lig = Math.max(0, Math.min(1, l));
  const c = (1 - Math.abs(2 * lig - 1)) * sat;
  const x = c * (1 - Math.abs(((hue / 60) % 2) - 1));
  const m = lig - c / 2;
  let r1 = 0; let g1 = 0; let b1 = 0;
  if (hue < 60) { r1 = c; g1 = x; }
  else if (hue < 120) { r1 = x; g1 = c; }
  else if (hue < 180) { g1 = c; b1 = x; }
  else if (hue < 240) { g1 = x; b1 = c; }
  else if (hue < 300) { r1 = x; b1 = c; }
  else { r1 = c; b1 = x; }
  return [(r1 + m) * 255, (g1 + m) * 255, (b1 + m) * 255];
}

function parseAlpha(raw) {
  if (raw === undefined || raw === null || raw === '') return 1;
  const s = String(raw).trim();
  if (s.endsWith('%')) {
    const pct = Number(s.slice(0, -1));
    return Number.isFinite(pct) ? pct / 100 : 1;
  }
  const n = Number(s);
  return Number.isFinite(n) ? n : 1;
}

export function parseColorLuminance(raw) {
  if (!raw || typeof raw !== 'string') return null;
  const s = raw.trim().toLowerCase();
  if (!s || s === 'transparent') return null;

  let r; let g; let b;
  const hex = s.match(/^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/);
  if (hex) {
    const h = hex[1];
    if (h.length === 3 || h.length === 4) {
      if (h.length === 4 && parseInt(h[3] + h[3], 16) === 0) return null;
      r = parseInt(h[0] + h[0], 16);
      g = parseInt(h[1] + h[1], 16);
      b = parseInt(h[2] + h[2], 16);
    } else {
      if (h.length === 8 && parseInt(h.slice(6, 8), 16) === 0) return null;
      r = parseInt(h.slice(0, 2), 16);
      g = parseInt(h.slice(2, 4), 16);
      b = parseInt(h.slice(4, 6), 16);
    }
  } else {
    const rgb = s.match(
      /^rgba?\(\s*(\d+(?:\.\d+)?)\s*[,\s]\s*(\d+(?:\.\d+)?)\s*[,\s]\s*(\d+(?:\.\d+)?)(?:\s*[,/]\s*([\d.%]+))?\s*\)$/,
    );
    if (rgb) {
      if (parseAlpha(rgb[4]) <= 0) return null;
      r = Number(rgb[1]);
      g = Number(rgb[2]);
      b = Number(rgb[3]);
    } else {
      const hsl = s.match(
        /^hsla?\(\s*(-?\d+(?:\.\d+)?)(?:deg)?\s*[,\s]\s*(\d+(?:\.\d+)?)%\s*[,\s]\s*(\d+(?:\.\d+)?)%(?:\s*[,/]\s*([\d.%]+))?\s*\)$/,
      );
      if (!hsl) return null;
      if (parseAlpha(hsl[4]) <= 0) return null;
      [r, g, b] = hslToRgb(Number(hsl[1]), Number(hsl[2]) / 100, Number(hsl[3]) / 100);
    }
  }
  if (![r, g, b].every(n => Number.isFinite(n) && n >= 0 && n <= 255)) return null;
  return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255;
}

function resolveColorViaProbe(doc, rawColor) {
  if (!rawColor || !doc?.createElement || !doc?.body?.appendChild || !doc?.body?.removeChild) {
    return null;
  }
  if (typeof window === 'undefined' || typeof window.getComputedStyle !== 'function') return null;
  let probe = null;
  try {
    probe = doc.createElement('span');
    if (!probe.style) return null;
    probe.style.display = 'none';
    probe.style.color = rawColor;
    doc.body.appendChild(probe);
    const resolved = window.getComputedStyle(probe).color;
    return parseColorLuminance(resolved);
  } catch {
    return null;
  } finally {
    if (probe && probe.parentNode === doc.body) {
      try {
        doc.body.removeChild(probe);
      } catch {
        // Ignore cleanup failure in mock DOMs.
      }
    }
  }
}

function readThemePolarityFromProps(doc, props) {
  try {
    if (typeof window === 'undefined' || !doc?.documentElement || typeof window.getComputedStyle !== 'function') {
      return '';
    }
    const cs = window.getComputedStyle(doc.documentElement);
    for (const prop of props) {
      const raw = cs.getPropertyValue(prop);
      if (!raw || !raw.trim()) continue;
      let lum = parseColorLuminance(raw);
      if (lum === null) lum = resolveColorViaProbe(doc, raw.trim());
      if (lum !== null) return lum < 0.45 ? 'dark' : 'light';
    }
  } catch {
    // Ignore unsupported CSSOM environments.
  }
  return '';
}

function hasCssProp(doc, prop) {
  try {
    if (typeof window === 'undefined' || !doc?.documentElement || typeof window.getComputedStyle !== 'function') {
      return false;
    }
    return Boolean(window.getComputedStyle(doc.documentElement).getPropertyValue(prop).trim());
  } catch {
    return false;
  }
}

function detectMediaTheme() {
  try {
    if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
      if (window.matchMedia('(prefers-color-scheme: dark)').matches) return 'dark';
      if (window.matchMedia('(prefers-color-scheme: light)').matches) return 'light';
    }
  } catch {
    // Ignore headless environments.
  }
  return '';
}

export function resolveEffectiveTheme(pref, mediaHint, hostHint, preferLiveMedia = false) {
  if (pref === 'dark' || pref === 'light') return pref;
  if (mediaHint === 'dark') return 'dark';
  if (preferLiveMedia && mediaHint === 'light') return 'light';
  if (hostHint === 'dark' || hostHint === 'light') return hostHint;
  if (mediaHint === 'light') return 'light';
  return 'light';
}

export function formatClock(epochSec) {
  if (!Number.isFinite(epochSec) || epochSec <= 0) return '—';
  const date = new Date(epochSec * 1000);
  const pad = n => String(n).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

export function classifyLogLine(line) {
  if (LOG_ERROR_RE.test(line)) return 'error';
  if (LOG_WARN_RE.test(line)) return 'warn';
  return 'info';
}

export function filterLogs(lines, query = '', errorsOnly = false) {
  const needle = String(query || '').trim().toLowerCase();
  const list = Array.isArray(lines) ? lines : [];
  const out = [];
  for (let i = list.length - 1; i >= 0; i -= 1) {
    const line = String(list[i] ?? '');
    if (errorsOnly && !LOG_ALERT_RE.test(line)) continue;
    if (needle && !line.toLowerCase().includes(needle)) continue;
    out.push(line);
  }
  return out;
}

export function formatOutcome(outcome, detail = '') {
  if (outcome === 'stopped') return { label: '已强停', tone: 'ok' };
  if (outcome === 'error') {
    return { label: detail ? `强停失败 · ${detail}` : '强停失败', tone: 'bad' };
  }
  const detailMap = {
    paused: '已暂停',
    foreground: '位于前台',
    'foreground-dumpsys': '位于前台',
    'active-audio': '正在播放音频',
    'core-protected': '核心保护',
    'default-launcher': '默认桌面',
    'active-ime': '启用输入法',
    whitelisted: '白名单豁免',
    'not-blacklisted': '不在黑名单',
    'system-app-protected': '系统应用保护',
  };
  return {
    label: detailMap[detail] ? `已跳过 · ${detailMap[detail]}` : detail ? `已跳过 · ${detail}` : '已跳过',
    tone: 'neutral',
  };
}

function isAppCheckedForFilter(app, listKey) {
  if (listKey === 'whitelist') {
    return app.thirdParty ? Boolean(app.whitelisted) : Boolean(app.blacklisted || app.whitelisted);
  }
  return Boolean(app.blacklisted);
}

export function filterApps(apps, query = '', filterMode = 'all', listKey = 'whitelist', labels = new Map(), options = {}) {
  const needle = String(query || '').trim().toLowerCase();
  const showSystemApps = options.showSystemApps !== undefined ? Boolean(options.showSystemApps) : true;
  const sortBy = VALID_SORT_MODES.has(options.sortBy) ? options.sortBy : 'selected';
  const reverseOrder = Boolean(options.reverseOrder);
  const list = Array.isArray(apps) ? apps : [];
  const labelFor = app => (labels instanceof Map ? labels.get(app.pkg) : '') || '';

  const out = list.filter(app => {
    if (!showSystemApps && filterMode !== 'system' && !app.thirdParty) return false;
    const checked = isAppCheckedForFilter(app, listKey);
    if (filterMode === 'checked' && !checked) return false;
    if (filterMode === 'target' && !app.target) return false;
    if (filterMode === 'thirdParty' && !app.thirdParty) return false;
    if (filterMode === 'system' && app.thirdParty) return false;
    if (needle) {
      const label = labelFor(app).toLowerCase();
      if (!app.pkg.toLowerCase().includes(needle) && !label.includes(needle)) return false;
    }
    return true;
  });

  const dir = reverseOrder ? -1 : 1;
  out.sort((a, b) => {
    if (sortBy === 'selected') {
      const aChecked = isAppCheckedForFilter(a, listKey);
      const bChecked = isAppCheckedForFilter(b, listKey);
      if (aChecked !== bChecked) return dir * (aChecked ? -1 : 1);
      if (a.thirdParty !== b.thirdParty) return dir * (a.thirdParty ? -1 : 1);
    }
    if (sortBy === 'name') {
      const la = (labelFor(a) || a.pkg).toLowerCase();
      const lb = (labelFor(b) || b.pkg).toLowerCase();
      if (la !== lb) return dir * la.localeCompare(lb);
    }
    return dir * (a.pkg < b.pkg ? -1 : a.pkg > b.pkg ? 1 : 0);
  });
  return out;
}

export function reconcileAppsWithStatus(appsData, status) {
  const wlSet = new Set(status?.whitelist || []);
  const blSet = new Set(status?.blacklist || []);
  const launcher = status?.daemon?.protectedLauncher || '';
  const imeSet = new Set(status?.daemon?.protectedImes || []);
  const mode = status?.config?.mode || 'whitelist';
  const allowSys = Boolean(status?.config?.allowSystemApps);

  const computeTarget = (thirdParty, wl, bl, locked) => {
    if (locked) return false;
    if (mode === 'whitelist') {
      return !wl && (thirdParty || (allowSys && bl));
    }
    return bl && (thirdParty || allowSys);
  };

  if (!appsData?.apps) {
    const union = Array.from(new Set([...wlSet, ...blSet]));
    return union.map(pkg => {
      const coreProtected = isCoreProtectedPackage(pkg);
      const defaultLauncher = Boolean(launcher && pkg === launcher);
      const activeIme = imeSet.has(pkg);
      const whitelisted = wlSet.has(pkg);
      const blacklisted = blSet.has(pkg);
      const thirdParty = !coreProtected;
      const locked = coreProtected || defaultLauncher || activeIme;
      return {
        pkg,
        thirdParty,
        whitelisted,
        blacklisted,
        coreProtected,
        defaultLauncher,
        activeIme,
        target: computeTarget(thirdParty, whitelisted, blacklisted, locked),
      };
    });
  }

  return appsData.apps.map(app => {
    const whitelisted = status ? wlSet.has(app.pkg) : Boolean(app.whitelisted);
    const blacklisted = status ? blSet.has(app.pkg) : Boolean(app.blacklisted);
    const coreProtected = Boolean(app.coreProtected || isCoreProtectedPackage(app.pkg));
    const defaultLauncher = status ? Boolean(launcher && app.pkg === launcher) : Boolean(app.defaultLauncher);
    const activeIme = status ? imeSet.has(app.pkg) : Boolean(app.activeIme);
    const locked = coreProtected || defaultLauncher || activeIme;
    return {
      ...app,
      whitelisted,
      blacklisted,
      coreProtected,
      defaultLauncher,
      activeIme,
      target: computeTarget(app.thirdParty, whitelisted, blacklisted, locked),
    };
  });
}

export function resolveAppRowState(app, mode, allowSys, lockedUi) {
  const locked = Boolean(app.coreProtected || app.defaultLauncher || app.activeIme);
  let listKey = mode;
  let checked = mode === 'whitelist' ? Boolean(app.whitelisted) : Boolean(app.blacklisted);
  let actionMode = checked ? 'remove' : 'add';
  let switchDisabled = lockedUi;
  let ariaLabel = '';

  if (mode === 'whitelist') {
    if (app.thirdParty) {
      listKey = 'whitelist';
      checked = Boolean(app.whitelisted);
      actionMode = checked ? 'remove' : 'add';
      switchDisabled = lockedUi || (!checked && locked);
      ariaLabel = `${checked ? '移出' : '加入'}白名单 ${app.pkg}`;
    } else if (app.whitelisted) {
      // Allow cleaning up system apps placed in whitelist.txt so blacklist overrides can apply.
      listKey = 'whitelist';
      checked = true;
      actionMode = 'remove';
      switchDisabled = lockedUi;
      ariaLabel = `移出白名单 ${app.pkg}`;
    } else {
      listKey = 'blacklist';
      checked = Boolean(app.blacklisted);
      actionMode = checked ? 'remove' : 'add';
      switchDisabled = lockedUi || (locked ? !checked : (!allowSys && !checked));
      ariaLabel = `${checked ? '移出' : '加入'}系统强停黑名单 ${app.pkg}`;
    }
  } else {
    listKey = 'blacklist';
    checked = Boolean(app.blacklisted);
    actionMode = checked ? 'remove' : 'add';
    switchDisabled = lockedUi || (!checked && locked);
    ariaLabel = `${checked ? '移出' : '加入'}黑名单 ${app.pkg}`;
  }

  return { locked, listKey, checked, actionMode, switchDisabled, ariaLabel };
}

function createEl(doc, tag, className, text) {
  const el = doc.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined) el.textContent = text;
  return el;
}

function createPill(doc, text, tone = 'neutral') {
  return createEl(doc, 'span', `pill pill-${tone}`, text);
}

function createAppTag(doc, text, tone = 'neutral') {
  return createEl(doc, 'span', `app-tag app-tag-${tone}`, text);
}

function getPackageToneIndex(pkg) {
  let hash = 0;
  for (let i = 0; i < pkg.length; i += 1) {
    hash = (hash * 31 + pkg.charCodeAt(i)) >>> 0;
  }
  return hash % 6;
}

function getAppMonogram(label, pkg) {
  const source = label && label !== pkg ? label.trim() : (pkg.split('.').pop() || pkg).trim();
  if (!source) return 'AP';
  if (/[^\x00-\x7f]/.test(source[0])) {
    return source[0];
  }
  const letters = source.replace(/[^A-Za-z0-9]/g, '');
  return (letters.slice(0, 2) || source.slice(0, 2)).toUpperCase();
}

const DEFAULT_CONFIG = Object.freeze({
  mode: 'whitelist', delayMs: 800, skipActiveAudio: true,
  allowSystemApps: false, purgeOnUninstall: false, logLevel: 'info',
});

function makeConfigDraft(config) {
  return { ...validateConfig(config), delayMs: String(config.delayMs) };
}

function inspectConfigDraft(draft, baseline) {
  if (!draft || !baseline) return { dirtyCount: 0, config: null, error: '' };
  const dirtyCount = CONFIG_KEYS.filter(key => draft[key] !== (
    key === 'delayMs' ? String(baseline[key]) : baseline[key]
  )).length;
  if (!/^[1-9]\d{2,4}$/.test(draft.delayMs)
      || Number(draft.delayMs) < 100 || Number(draft.delayMs) > 30000) {
    return { dirtyCount, config: null, error: '请输入 100–30000 之间的规范整数毫秒值' };
  }
  try {
    return { dirtyCount, config: validateConfig({ ...draft, delayMs: Number(draft.delayMs) }), error: '' };
  } catch (error) {
    return { dirtyCount, config: null, error: error.message };
  }
}

export function mountApp(doc, apiCall, options = {}) {
  if (typeof apiCall !== 'function') throw new TypeError('An explicit UI client is required');
  const enrichAppMeta = typeof options.appMetadata === 'function' ? options.appMetadata : async () => new Map();
  const preferenceStorage = typeof options.preferenceStorage === 'function' ? options.preferenceStorage : () => null;
  const presentMessage = typeof options.presentMessage === 'function' ? options.presentMessage : value => String(value);
  const autoPollMs = Number.isFinite(options.autoPollMs) ? options.autoPollMs : 15000;
  const nowFn = options.nowSec || (() => Math.floor(Date.now() / 1000));

  const configSwitchMap = new Map();
  const registerConfigSwitch = (btn, fallbackKey) => {
    if (!btn) return;
    const key = btn.dataset?.configKey || fallbackKey;
    if (key && !configSwitchMap.has(btn)) configSwitchMap.set(btn, key);
  };
  for (const btn of doc.querySelectorAll('.config-switch')) registerConfigSwitch(btn);
  registerConfigSwitch(doc.getElementById('switch-skip-audio'), 'SKIP_ACTIVE_AUDIO');
  registerConfigSwitch(doc.getElementById('switch-allow-system'), 'ALLOW_SYSTEM_APPS');
  registerConfigSwitch(doc.getElementById('switch-purge-uninstall'), 'PURGE_ON_UNINSTALL');

  const els = {
    connectionPill: doc.getElementById('connection-pill'),
    themeBtn: doc.getElementById('btn-theme'),
    themeSegBtns: Array.from(doc.querySelectorAll('.theme-seg-btn')),
    themeModeHint: doc.getElementById('theme-mode-hint'),
    refreshBtn: doc.getElementById('refresh'),
    applyConfigBtn: doc.getElementById('apply-config'),
    refreshConfigBtn: doc.getElementById('refresh-config'),
    cancelConfigRefreshBtn: doc.getElementById('cancel-config-refresh'),
    configDraftState: doc.getElementById('config-draft-state'),
    configDraftHint: doc.getElementById('config-draft-hint'),
    configActionMessage: doc.getElementById('config-action-message'),
    configRefreshHint: doc.getElementById('config-refresh-hint'),
    applyListsBtn: doc.getElementById('apply-lists'),
    refreshListsBtn: doc.getElementById('refresh-lists'),
    cancelListsRefreshBtn: doc.getElementById('cancel-lists-refresh'),
    listsDraftState: doc.getElementById('lists-draft-state'),
    listsDraftHint: doc.getElementById('lists-draft-hint'),
    listsActionMessage: doc.getElementById('lists-action-message'),
    listsRefreshHint: doc.getElementById('lists-refresh-hint'),
    listsPending: doc.getElementById('lists-pending'),
    errorBanner: doc.getElementById('error-banner'),
    heroCard: doc.getElementById('hero-card'),
    statusDot: doc.getElementById('status-dot'),
    daemonStatus: doc.getElementById('daemon-status'),
    daemonPid: doc.getElementById('daemon-pid'),
    daemonFw: doc.getElementById('daemon-fw'),
    daemonMessage: doc.getElementById('daemon-message'),
    btnStart: doc.getElementById('btn-start'),
    btnPause: doc.getElementById('btn-pause'),
    stopCount: doc.getElementById('stop-count'),
    skippedCount: doc.getElementById('skipped-count'),
    listCountLabel: doc.getElementById('list-count-label'),
    listCount: doc.getElementById('list-count'),
    activeModeFoot: doc.getElementById('active-mode-foot'),
    updatedAt: doc.getElementById('updated-at'),
    appsListTitle: doc.getElementById('apps-list-title'),
    appsModeHint: doc.getElementById('apps-mode-hint'),
    toggleShowSystem: doc.getElementById('toggle-show-system'),
    btnAppsMenu: doc.getElementById('btn-apps-menu'),
    appsOptionsMenu: doc.getElementById('apps-options-menu'),
    sortOptionBtns: Array.from(doc.querySelectorAll('[data-sort-option]')),
    menuShowSystem: doc.getElementById('menu-show-system'),
    menuReverseOrder: doc.getElementById('menu-reverse-order'),
    menuToggleManual: doc.getElementById('menu-toggle-manual'),
    reloadAppsBtn: doc.getElementById('reload-apps'),
    appSearch: doc.getElementById('app-search'),
    appSearchClear: doc.getElementById('app-search-clear'),
    appFilterChips: Array.from(doc.querySelectorAll('.app-filter-chip')),
    appsScopeBar: doc.getElementById('apps-scope-bar'),
    appsScopeText: doc.getElementById('apps-scope-text'),
    btnRevealSystem: doc.getElementById('btn-reveal-system'),
    manualPkgWrap: doc.getElementById('manual-pkg-wrap'),
    manualPkgForm: doc.getElementById('manual-pkg-form'),
    manualPkgList: doc.getElementById('manual-pkg-list'),
    manualPkgInput: doc.getElementById('manual-pkg-input'),
    manualPkgAdd: doc.getElementById('manual-pkg-add'),
    appsList: doc.getElementById('apps-list'),
    appsPagination: doc.getElementById('apps-pagination'),
    historyCount: doc.getElementById('history-count'),
    historyList: doc.getElementById('history-list'),
    logCount: doc.getElementById('log-count'),
    copyLogsBtn: doc.getElementById('copy-logs'),
    clearLogsBtn: doc.getElementById('clear-logs'),
    clearHint: doc.getElementById('clear-hint'),
    logSearch: doc.getElementById('log-search'),
    logErrorsOnly: doc.getElementById('log-errors-only'),
    logs: doc.getElementById('logs'),
    modeSegBtns: Array.from(doc.querySelectorAll('.mode-seg-btn')),
    delayForm: doc.getElementById('delay-form'),
    delayInput: doc.getElementById('delay-input'),
    saveDelayBtn: doc.getElementById('save-delay'),
    delayPresetBtns: Array.from(doc.querySelectorAll('.chip-btn[data-delay]')),
    configSwitchEntries: Array.from(configSwitchMap.entries()),
    switchSkipAudio: doc.getElementById('switch-skip-audio'),
    switchAllowSystem: doc.getElementById('switch-allow-system'),
    switchPurgeUninstall: doc.getElementById('switch-purge-uninstall'),
    logLevelChips: Array.from(doc.querySelectorAll('.log-level-chip')),
    protectedSummary: doc.getElementById('protected-summary'),
    btnRestartDaemon: doc.getElementById('btn-restart-daemon'),
    btnResetConfig: doc.getElementById('btn-reset-config'),
    resetHint: doc.getElementById('reset-hint'),
    tabBtns: Array.from(doc.querySelectorAll('.tab-btn')),
    tabPanels: Array.from(doc.querySelectorAll('.panel')),
    tabAppsBadge: doc.getElementById('tab-apps-badge'),
    tabLogsBadge: doc.getElementById('tab-logs-badge'),
    toast: doc.getElementById('toast'),
  };

  const state = {
    status: null,
    configBaseline: null,
    configDraft: null,
    baseConfigRevision: '',
    draftVersion: 0,
    policyCommitSeq: 0,
    applyingConfig: false,
    refreshingConfig: false,
    configRefreshArmed: false,
    configConflict: false,
    configNotice: '',
    configNoticeTone: 'neutral',
    listsBaseline: null,
    listsDraft: null,
    listsDraftVersion: 0,
    listsCommitSeq: 0,
    applyingLists: false,
    refreshingLists: false,
    listsRefreshArmed: false,
    listsConflict: false,
    listsNotice: '',
    listsNoticeTone: 'neutral',
    lastListsPendingSig: '',
    appsData: null,
    appLabels: new Map(),
    appMeta: new Map(),
    appFilter: 'all',
    showSystemApps: typeof options.showSystemApps === 'boolean' ? options.showSystemApps : false,
    hasExplicitShowSystemOpt: typeof options.showSystemApps === 'boolean',
    appSortBy: 'selected',
    appReverseOrder: false,
    manualPkgOpen: false,
    menuOpen: false,
    appsPageLimit: PAGE_SIZE,
    busy: false,
    syncing: false,
    syncInFlight: false,
    appsLoading: false,
    appsNeedRender: true,
    activity: null,
    activityLoading: false,
    activityError: '',
    activityCommitSeq: 0,
    lastActivitySec: 0,
    activeTab: 'panel-apps',
    clearArmed: false,
    lastSyncSec: 0,
    themePref: 'auto',
    mediaLiveChanged: false,
    lastSyncedMode: '',
    lastProtectedSig: '',
    lastAppsSig: '',
    lastHistorySig: '',
    lastLogsSig: '',
  };

  let clearArmTimer = null;
  let configRefreshArmTimer = null;
  let listsRefreshArmTimer = null;
  let toastTimer = null;
  let pollTimer = null;
  let appSearchTimer = null;
  let logSearchTimer = null;
  let labelAbortController = null;
  let labelRenderTimer = null;
  let errorOwner = '';
  let destroyed = false;

  function loadShowSystemPref() {
    if (state.hasExplicitShowSystemOpt) return;
    try {
      const storage = preferenceStorage();
      if (storage) {
        const stored = storage.getItem(SHOW_SYSTEM_STORAGE_KEY);
        if (stored === '1' || stored === 'true') state.showSystemApps = true;
        else if (stored === '0' || stored === 'false') state.showSystemApps = false;
      }
    } catch {
      // Ignore storage failures.
    }
  }

  function saveShowSystemPref(next) {
    try {
      const storage = preferenceStorage();
      if (storage) {
        storage.setItem(SHOW_SYSTEM_STORAGE_KEY, next ? '1' : '0');
      }
    } catch {
      // Ignore storage failures.
    }
  }

  function syncToolbarOptionsUi() {
    if (els.toggleShowSystem) {
      els.toggleShowSystem.classList.toggle('is-active', state.showSystemApps);
      els.toggleShowSystem.setAttribute('aria-pressed', state.showSystemApps ? 'true' : 'false');
    }
    if (els.menuShowSystem) {
      els.menuShowSystem.classList.toggle('is-selected', state.showSystemApps);
      els.menuShowSystem.setAttribute('aria-checked', state.showSystemApps ? 'true' : 'false');
    }
    if (els.menuReverseOrder) {
      els.menuReverseOrder.classList.toggle('is-selected', state.appReverseOrder);
      els.menuReverseOrder.setAttribute('aria-checked', state.appReverseOrder ? 'true' : 'false');
    }
    for (const btn of els.sortOptionBtns) {
      const selected = btn.dataset?.sortOption === state.appSortBy;
      btn.classList.toggle('is-selected', selected);
      btn.setAttribute('aria-checked', selected ? 'true' : 'false');
    }
    if (els.appSearchClear) {
      els.appSearchClear.hidden = !els.appSearch.value;
    }
  }

  function setMenuOpen(open) {
    state.menuOpen = Boolean(open);
    if (els.appsOptionsMenu) els.appsOptionsMenu.hidden = !state.menuOpen;
    if (els.btnAppsMenu) els.btnAppsMenu.setAttribute('aria-expanded', state.menuOpen ? 'true' : 'false');
  }

  function setShowSystemApps(next, { announce = false } = {}) {
    state.showSystemApps = Boolean(next);
    state.appsPageLimit = PAGE_SIZE;
    saveShowSystemPref(state.showSystemApps);
    syncToolbarOptionsUi();
    renderApps(true);
    if (announce) {
      showToast(state.showSystemApps ? '已显示系统应用' : '已隐藏系统应用');
    }
  }

  function loadThemePref() {
    try {
      const storage = preferenceStorage();
      if (storage) {
        const stored = storage.getItem(THEME_STORAGE_KEY);
        if (VALID_THEME_PREFS.has(stored)) state.themePref = stored;
      }
    } catch {
      // Ignore storage failures.
    }
  }

  function saveThemePref(next) {
    if (!VALID_THEME_PREFS.has(next)) return;
    state.themePref = next;
    try {
      const storage = preferenceStorage();
      if (storage) {
        storage.setItem(THEME_STORAGE_KEY, next);
      }
    } catch {
      // Ignore storage failures.
    }
  }

  function applyTheme(announce = false) {
    const camelHint = readThemePolarityFromProps(doc, [
      '--background',
      '--surface',
      '--surfaceContainer',
      '--tonalSurface',
    ]);
    const hostHint =
      camelHint || readThemePolarityFromProps(doc, ['--md-sys-color-background', '--md-sys-color-surface']);
    const resolved = resolveEffectiveTheme(state.themePref, detectMediaTheme(), hostHint, state.mediaLiveChanged);
    const hasCamelTokens = Boolean(camelHint) || hasCssProp(doc, '--primary');
    const monetActive = Boolean(hostHint && hostHint === resolved && hasCamelTokens);

    if (doc.documentElement) {
      if (doc.documentElement.dataset) {
        doc.documentElement.dataset.theme = resolved;
        doc.documentElement.dataset.themePref = state.themePref;
        doc.documentElement.dataset.monet = monetActive ? '1' : '0';
      }
      if (doc.documentElement.style) doc.documentElement.style.colorScheme = resolved;
    }

    if (els.themeBtn) {
      const prefLabel = state.themePref === 'auto'
        ? `跟随系统（当前${resolved === 'dark' ? '深色' : '浅色'}）`
        : state.themePref === 'dark' ? '深色模式' : '浅色模式';
      els.themeBtn.setAttribute('aria-label', `切换明暗主题（当前：${prefLabel}）`);
      els.themeBtn.setAttribute('title', `主题：${prefLabel}`);
      if (typeof els.themeBtn.querySelectorAll === 'function') {
        for (const svg of els.themeBtn.querySelectorAll('[data-theme-icon]')) {
          svg.hidden = svg.dataset?.themeIcon !== state.themePref;
        }
      }
    }

    for (const seg of els.themeSegBtns) {
      const active = seg.dataset?.themeOption === state.themePref;
      seg.classList.toggle('is-active', active);
      seg.setAttribute('aria-pressed', active ? 'true' : 'false');
    }

    if (els.themeModeHint) {
      els.themeModeHint.textContent = state.themePref === 'auto'
        ? `跟随系统或宿主主题（当前${resolved === 'dark' ? '深色' : '浅色'}）`
        : state.themePref === 'dark' ? '已固定深色' : '已固定浅色';
    }

    if (announce) {
      showToast(state.themePref === 'auto'
        ? `主题：跟随系统（当前${resolved === 'dark' ? '深色' : '浅色'}）`
        : state.themePref === 'dark' ? '主题：已切换为深色模式' : '主题：已切换为浅色模式');
    }
    return resolved;
  }

  function showToast(message, tone = 'neutral') {
    if (!els.toast) return;
    clearTimeout(toastTimer);
    els.toast.textContent = presentMessage(message);
    els.toast.dataset.tone = tone;
    els.toast.setAttribute('role', tone === 'error' ? 'alert' : 'status');
    els.toast.setAttribute('aria-live', tone === 'error' ? 'assertive' : 'polite');
    els.toast.hidden = false;
    toastTimer = setTimeout(() => {
      els.toast.hidden = true;
    }, 2800);
  }

  function setError(message, owner = 'general') {
    errorOwner = message ? owner : '';
    if (!els.errorBanner) return;
    if (!message) {
      els.errorBanner.hidden = true;
      els.errorBanner.textContent = '';
      return;
    }
    els.errorBanner.textContent = message;
    els.errorBanner.hidden = false;
  }

  function draftInfo() {
    return inspectConfigDraft(state.configDraft, state.configBaseline);
  }

  function setConfigNotice(message = '', tone = 'neutral') {
    if (message) message = presentMessage(message);
    state.configNotice = message;
    state.configNoticeTone = tone;
    renderConfigActions();
  }

  function renderConfigActions() {
    const info = draftInfo();
    if (els.configDraftState) {
      const message = state.applyingConfig ? '正在保存配置…'
        : !state.configBaseline ? '正在读取配置…'
          : state.configConflict ? '设备配置已变化，请刷新'
            : info.dirtyCount > 0 ? `${info.dirtyCount} 项未应用更改`
              : state.status?.configRevision !== state.baseConfigRevision ? '设备配置已变化，可刷新同步' : '配置与设备一致';
      els.configDraftState.textContent = presentMessage(message);
    }
    if (els.configDraftHint) {
      els.configDraftHint.textContent = info.error || '策略修改先暂存，点击“应用更改”后保存。名单草稿独立保留；关闭页面会丢失未应用更改。';
      els.configDraftHint.dataset.tone = info.error ? 'bad' : 'neutral';
    }
    if (els.applyConfigBtn) {
      els.applyConfigBtn.disabled = !state.configBaseline || !info.config || info.dirtyCount === 0
        || state.applyingConfig || state.applyingLists || state.refreshingConfig || state.refreshingLists || state.busy || state.configConflict;
      els.applyConfigBtn.textContent = state.applyingConfig ? '保存中…' : '应用更改';
    }
    if (els.refreshConfigBtn) {
      els.refreshConfigBtn.disabled = isUiLocked();
      els.refreshConfigBtn.textContent = state.configRefreshArmed ? '确认刷新' : '刷新';
    }
    if (els.cancelConfigRefreshBtn) {
      els.cancelConfigRefreshBtn.hidden = !state.configRefreshArmed;
      els.cancelConfigRefreshBtn.disabled = state.refreshingConfig;
    }
    if (els.configRefreshHint) els.configRefreshHint.hidden = !state.configRefreshArmed;
    if (els.configActionMessage) {
      els.configActionMessage.textContent = state.configNotice;
      els.configActionMessage.hidden = !state.configNotice;
      els.configActionMessage.dataset.tone = state.configNoticeTone;
    }
    const refreshLabel = '刷新运行状态与应用信息（保留未应用更改）';
    els.refreshBtn.setAttribute('aria-label', refreshLabel);
    els.refreshBtn.setAttribute('title', refreshLabel);
  }

  function resetConfigRefreshArm() {
    state.configRefreshArmed = false;
    clearTimeout(configRefreshArmTimer);
    configRefreshArmTimer = null;
    renderConfigActions();
  }

  function updateConfigDraft(key, value) {
    if (!state.configDraft || state.applyingConfig || !CONFIG_KEYS.includes(key)) return;
    if (state.configDraft[key] === value) return;
    state.configDraft = { ...state.configDraft, [key]: value };
    state.draftVersion += 1;
    resetConfigRefreshArm();
    if (!state.configConflict) setConfigNotice('');
    if (state.status) renderPolicy(state.status);
    updateControlsAvailability();
  }

  function listsFromStatus(data) {
    return validateListsSnapshot({
      mode: data.config.mode, allowSystemApps: data.config.allowSystemApps,
      whitelist: data.whitelist, blacklist: data.blacklist,
    }, { bounded: false });
  }

  function listsInfo() {
    if (!state.listsBaseline || !state.listsDraft) return { dirtyCount: 0, error: '' };
    try {
      validateLists({ whitelist: state.listsBaseline.whitelist, blacklist: state.listsBaseline.blacklist });
    } catch {
      return { dirtyCount: 0, error: '现有名单超过批量编辑上限（每份 1024 项、16384 字节）。名单完整保留；请先在设备配置文件中精简后刷新。' };
    }
    let dirtyCount = 0;
    for (const key of ['whitelist', 'blacklist']) {
      const before = new Set(state.listsBaseline[key]);
      const after = new Set(state.listsDraft[key]);
      for (const pkg of before) if (!after.has(pkg)) dirtyCount += 1;
      for (const pkg of after) if (!before.has(pkg)) dirtyCount += 1;
    }
    return { dirtyCount, error: '' };
  }

  function listsViewStatus() {
    if (!state.status || !state.listsBaseline || !state.listsDraft) return state.status;
    return {
      ...state.status, ...state.listsDraft,
      config: { ...state.status.config, mode: state.listsBaseline.mode, allowSystemApps: state.listsBaseline.allowSystemApps },
    };
  }

  function isListsEditingLocked() {
    return !state.listsBaseline || state.applyingLists || Boolean(listsInfo().error);
  }

  function setListsNotice(message = '', tone = 'neutral') {
    if (message) message = presentMessage(message);
    state.listsNotice = message;
    state.listsNoticeTone = tone;
    renderListsActions();
  }

  function renderPendingLists() {
    if (!els.listsPending) return;
    const changes = [];
    if (state.listsBaseline && state.listsDraft) {
      for (const key of ['whitelist', 'blacklist']) {
        const before = new Set(state.listsBaseline[key]);
        const after = new Set(state.listsDraft[key]);
        for (const pkg of before) if (!after.has(pkg)) changes.push([key, pkg, false]);
        for (const pkg of after) if (!before.has(pkg)) changes.push([key, pkg, true]);
      }
    }
    const signature = JSON.stringify(changes);
    if (signature !== state.lastListsPendingSig) {
      state.lastListsPendingSig = signature;
      els.listsPending.hidden = changes.length === 0;
      const frag = doc.createDocumentFragment();
      for (const [key, pkg, selected] of changes) {
        const row = createEl(doc, 'div', 'lists-pending-row');
        const copy = createEl(doc, 'div', 'lists-pending-copy');
        copy.appendChild(createEl(doc, 'strong', '', `${key === 'whitelist' ? '白名单' : '黑名单'} · ${selected ? '加入' : '移出'}`));
        copy.appendChild(createEl(doc, 'span', 'mono', pkg));
        const undo = createEl(doc, 'button', 'btn btn-tonal btn-sm', '撤销');
        undo.type = 'button';
        undo.dataset.listKey = key;
        undo.dataset.pkg = pkg;
        undo.dataset.undoSelected = String(!selected);
        undo.setAttribute('aria-label', `撤销${selected ? '加入' : '移出'}${key === 'whitelist' ? '白名单' : '黑名单'} ${pkg}`);
        row.appendChild(copy);
        row.appendChild(undo);
        frag.appendChild(row);
      }
      els.listsPending.replaceChildren(frag);
    }
    const editingLocked = isListsEditingLocked();
    for (const button of els.listsPending.querySelectorAll('[data-undo-selected]')) {
      button.disabled = editingLocked;
    }
  }

  function renderListsActions() {
    const info = listsInfo();
    if (els.listsDraftState) {
      const message = state.applyingLists ? '正在保存名单…'
        : !state.listsBaseline ? '正在读取名单…'
          : info.error ? '名单超出批量编辑上限'
            : state.listsConflict ? '名单或工作模式已变化，请刷新'
              : info.dirtyCount > 0 ? `${info.dirtyCount} 项未应用更改` : '名单与设备一致';
      els.listsDraftState.textContent = presentMessage(message);
    }
    if (els.listsDraftHint) {
      const mode = state.listsBaseline?.mode === 'blacklist' ? '黑名单' : '白名单';
      els.listsDraftHint.textContent = info.error || (state.listsConflict
        ? '草稿已保留。请在本页刷新并确认最新名单与工作模式，再重新选择。策略草稿不会被替换。'
        : info.dirtyCount > 0
          ? `按已应用的${mode}模式暂存；应用开关与手动添加会一起保存。关闭页面会丢失未应用更改。`
          : '应用开关与手动添加先暂存，点击“应用更改”后统一保存。关闭页面会丢失未应用更改。');
    }
    if (els.applyListsBtn) {
      els.applyListsBtn.disabled = !state.listsBaseline || Boolean(info.error) || info.dirtyCount === 0 || state.listsConflict
        || state.applyingLists || state.applyingConfig || state.refreshingLists || state.refreshingConfig || state.busy;
      els.applyListsBtn.textContent = state.applyingLists ? '保存中…' : '应用更改';
    }
    if (els.refreshListsBtn) {
      els.refreshListsBtn.disabled = isUiLocked();
      els.refreshListsBtn.textContent = state.listsRefreshArmed ? '确认刷新' : '刷新';
    }
    if (els.cancelListsRefreshBtn) {
      els.cancelListsRefreshBtn.hidden = !state.listsRefreshArmed;
      els.cancelListsRefreshBtn.disabled = state.refreshingLists;
    }
    if (els.listsRefreshHint) els.listsRefreshHint.hidden = !state.listsRefreshArmed;
    renderPendingLists();
    if (els.listsActionMessage) {
      els.listsActionMessage.textContent = state.listsNotice;
      els.listsActionMessage.hidden = !state.listsNotice;
      els.listsActionMessage.dataset.tone = state.listsNoticeTone;
    }
  }

  function resetListsRefreshArm() {
    state.listsRefreshArmed = false;
    clearTimeout(listsRefreshArmTimer);
    listsRefreshArmTimer = null;
    renderListsActions();
  }

  function stageListEntry(listKey, pkg, selected) {
    if (isListsEditingLocked() || !['whitelist', 'blacklist'].includes(listKey) || !isValidPackageName(pkg)) return false;
    const entries = new Set(state.listsDraft[listKey]);
    if (entries.has(pkg) === selected) return true;
    if (selected) entries.add(pkg); else entries.delete(pkg);
    try {
      state.listsDraft = validateLists({ ...state.listsDraft, [listKey]: [...entries] });
    } catch (error) {
      setListsNotice(error.message, 'bad');
      return false;
    }
    state.listsDraftVersion += 1;
    resetListsRefreshArm();
    if (!state.listsConflict) setListsNotice('');
    renderApps(true);
    updateControlsAvailability();
    return true;
  }

  function acceptListsStatus(data, { replaceLists = false, listsDraftVersion } = {}) {
    const incoming = listsFromStatus(data);
    const canReplace = replaceLists && listsDraftVersion === state.listsDraftVersion;
    if (!state.listsBaseline || canReplace
        || (listsInfo().dirtyCount === 0 && !state.applyingLists && !state.listsConflict)) {
      state.listsBaseline = incoming;
      state.listsDraft = validateLists({ whitelist: incoming.whitelist, blacklist: incoming.blacklist }, { bounded: false });
      if (canReplace) state.listsConflict = false;
    } else if (state.listsBaseline.mode !== incoming.mode
        || state.listsBaseline.allowSystemApps !== incoming.allowSystemApps) {
      state.listsConflict = true;
      setListsNotice('已应用的工作模式或系统应用权限已变化，名单草稿已保留。请在名单页刷新后重新选择。', 'bad');
    }
  }

  function acceptStatus(data, { replaceDraft = false, draftVersion, commitSeq, replaceLists = false, listsDraftVersion, listsCommitSeq } = {}) {
    let incoming = { ...data, ...validateConfigSnapshot(data) };
    // A status read started before a confirmed save must not undo that page's snapshot.
    if (commitSeq !== state.policyCommitSeq && state.status) {
      incoming = { ...incoming, config: state.status.config, configRevision: state.status.configRevision };
    }
    if (listsCommitSeq !== state.listsCommitSeq && state.status) {
      incoming = { ...incoming, whitelist: state.status.whitelist, blacklist: state.status.blacklist };
    }
    const canReplace = replaceDraft && draftVersion === state.draftVersion;
    const clean = draftInfo().dirtyCount === 0;
    if (!state.configBaseline || canReplace
        || (clean && !state.applyingConfig && !state.configConflict)) {
      state.configBaseline = { ...incoming.config };
      state.configDraft = makeConfigDraft(incoming.config);
      state.baseConfigRevision = incoming.configRevision;
      if (canReplace) state.configConflict = false;
    }
    acceptListsStatus(incoming, { replaceLists, listsDraftVersion });
    state.status = incoming;
    return incoming;
  }

  async function requestListsRefresh() {
    if (destroyed || isUiLocked()) return;
    if (listsInfo().dirtyCount > 0 && !state.listsRefreshArmed) {
      state.listsRefreshArmed = true;
      clearTimeout(listsRefreshArmTimer);
      listsRefreshArmTimer = setTimeout(resetListsRefreshArm, options.refreshConfirmMs || 5000);
      renderListsActions();
      return;
    }
    const version = state.listsDraftVersion;
    resetListsRefreshArm();
    state.refreshingLists = true;
    updateControlsAvailability();
    let refreshed = false;
    try {
      refreshed = await syncStatus({ replaceLists: true, listsDraftVersion: version, throwOnError: true });
      if (refreshed) {
        setListsNotice(version === state.listsDraftVersion
          ? '已从设备重新读取名单' : '设备状态已刷新，刷新期间的新编辑已保留', 'ok');
      }
    } catch (error) {
      setListsNotice(`刷新失败，未应用更改已保留：${error?.message || '读取名单失败'}`, 'bad');
    } finally {
      state.refreshingLists = false;
      updateControlsAvailability();
    }
    if (refreshed && !destroyed) void loadAppsList({ silent: true, refreshMeta: true });
  }

  async function applyListsDraft() {
    if (destroyed || !state.listsBaseline || listsInfo().dirtyCount === 0 || state.listsConflict
        || state.applyingLists || state.applyingConfig || state.refreshingLists || state.refreshingConfig || state.busy) return;
    const baseline = validateListsSnapshot(state.listsBaseline);
    const desired = validateLists(state.listsDraft);
    resetListsRefreshArm();
    state.applyingLists = true;
    setListsNotice('正在保存名单…');
    updateControlsAvailability();
    let saved = false;
    try {
      const result = await apiCall('apply-lists', baseline, desired);
      if (destroyed) return;
      const snapshot = validateListsSnapshot(result);
      if (result.ok !== true || typeof result.changed !== 'boolean'
          || snapshot.mode !== baseline.mode || snapshot.allowSystemApps !== baseline.allowSystemApps
          || JSON.stringify([snapshot.whitelist, snapshot.blacklist]) !== JSON.stringify([desired.whitelist, desired.blacklist])) {
        throw new Error('模块未确认所选名单保存成功');
      }
      state.listsCommitSeq += 1;
      state.listsBaseline = snapshot;
      state.listsDraft = validateLists({ whitelist: snapshot.whitelist, blacklist: snapshot.blacklist });
      state.listsConflict = false;
      state.status = { ...state.status, whitelist: snapshot.whitelist, blacklist: snapshot.blacklist };
      saved = true;
      setListsNotice(result.changed ? '名单已保存' : '名单已与设备一致', 'ok');
      renderAll(state.status);
    } catch (error) {
      if (destroyed) return;
      if (error?.code === 'LISTS_CONFLICT') {
        state.listsConflict = true;
        setListsNotice('设备名单或工作模式已变化，草稿已保留。请在本页刷新确认最新名单后重新选择。', 'bad');
      } else if (error?.code === 'LOCK_BUSY') {
        setListsNotice('模块正在处理其他操作，更改已保留。请稍后重新应用。', 'bad');
      } else {
        setListsNotice(`未确认名单保存成功，草稿已保留：${error?.message || '操作失败'}`, 'bad');
      }
    } finally {
      state.applyingLists = false;
      updateControlsAvailability();
    }
    if (saved && !destroyed) void syncStatus({ silent: true });
  }

  async function requestConfigRefresh() {
    if (destroyed || isUiLocked()) return;
    if (draftInfo().dirtyCount > 0 && !state.configRefreshArmed) {
      state.configRefreshArmed = true;
      clearTimeout(configRefreshArmTimer);
      configRefreshArmTimer = setTimeout(resetConfigRefreshArm, options.refreshConfirmMs || 5000);
      renderConfigActions();
      return;
    }
    const version = state.draftVersion;
    resetConfigRefreshArm();
    state.refreshingConfig = true;
    updateControlsAvailability();
    let refreshed = false;
    try {
      refreshed = await syncStatus({ replaceDraft: true, draftVersion: version, throwOnError: true });
      if (refreshed) {
        setConfigNotice(version === state.draftVersion
          ? '已从设备重新读取配置' : '设备状态已刷新，刷新期间的新编辑已保留', 'ok');
      }
    } catch (error) {
      setConfigNotice(`刷新失败，未应用更改已保留：${error?.message || '读取模块状态失败'}`, 'bad');
    } finally {
      state.refreshingConfig = false;
      updateControlsAvailability();
    }
    if (refreshed && !destroyed) void loadAppsList({ silent: true, refreshMeta: true });
  }

  async function applyConfigDraft() {
    const info = draftInfo();
    if (destroyed || state.applyingConfig || state.applyingLists || state.refreshingConfig || state.refreshingLists || state.busy
        || state.configConflict || !info.config || info.dirtyCount === 0) return;
    const desired = { ...info.config };
    const revision = state.baseConfigRevision;
    const previous = state.configBaseline;
    resetConfigRefreshArm();
    state.applyingConfig = true;
    setConfigNotice('正在保存配置…');
    updateControlsAvailability();
    let saved = false;
    try {
      const result = await apiCall('apply-config', revision, desired);
      if (destroyed) return;
      const snapshot = validateConfigSnapshot(result);
      if (result.ok !== true || typeof result.changed !== 'boolean') throw new Error('模块未确认配置保存成功');
      state.policyCommitSeq += 1;
      state.configBaseline = { ...snapshot.config };
      state.configDraft = makeConfigDraft(snapshot.config);
      state.baseConfigRevision = snapshot.configRevision;
      state.configConflict = false;
      state.status = { ...state.status, ...snapshot };
      acceptListsStatus(state.status);
      if (!previous.allowSystemApps && snapshot.config.allowSystemApps && !state.showSystemApps) {
        state.showSystemApps = true;
        saveShowSystemPref(true);
        syncToolbarOptionsUi();
      }
      saved = true;
      setConfigNotice(result.changed ? '配置已保存' : '配置已与设备一致', 'ok');
      renderAll(state.status);
    } catch (error) {
      if (destroyed) return;
      const message = error?.message || '操作失败';
      if (error?.code === 'CONFIG_CONFLICT') {
        state.configConflict = true;
        setConfigNotice(`设备配置已变化，草稿已保留。请点击刷新确认最新配置：${message}`, 'bad');
      } else if (error?.code === 'LOCK_BUSY') {
        setConfigNotice('模块正在处理其他操作，更改已保留。请稍后重新应用。', 'bad');
      } else {
        setConfigNotice(`未确认配置保存成功，草稿已保留：${message}`, 'bad');
      }
    } finally {
      state.applyingConfig = false;
      updateControlsAvailability();
    }
    // Saving is complete before optional reads start. A later read failure
    // cannot change a confirmed save into a failed write or lock draft editing.
    if (saved && !destroyed) {
      void syncStatus({ silent: true });
      if (previous.mode !== desired.mode || previous.allowSystemApps !== desired.allowSystemApps) {
        void loadAppsList({ silent: true });
      }
    }
  }

  function isUiLocked() {
    return state.busy || state.applyingConfig || state.applyingLists || state.refreshingConfig || state.refreshingLists || state.syncInFlight || state.appsLoading;
  }

  function updateControlsAvailability() {
    const ready = Boolean(state.status);
    const locked = isUiLocked();
    const configLocked = !ready || state.applyingConfig;
    const listsLocked = isListsEditingLocked();
    const running = Boolean(state.status?.daemon?.running);
    const disabled = Boolean(state.status?.daemon?.disabled);

    els.refreshBtn.disabled = locked;
    els.refreshBtn.classList.toggle('is-spinning', state.syncing || state.appsLoading);
    els.btnStart.hidden = !ready || running || disabled;
    els.btnStart.disabled = !ready || locked || running || disabled;
    els.btnPause.disabled = !ready || locked || !running || disabled;
    els.reloadAppsBtn.disabled = !ready || locked;
    if (els.manualPkgList) els.manualPkgList.disabled = listsLocked;
    els.manualPkgInput.disabled = listsLocked;
    els.manualPkgAdd.disabled = listsLocked;
    els.clearLogsBtn.disabled = !ready || locked;
    if (els.toggleShowSystem) els.toggleShowSystem.disabled = !ready;
    if (els.btnAppsMenu) els.btnAppsMenu.disabled = !ready;
    if (els.menuShowSystem) els.menuShowSystem.disabled = !ready;
    if (els.menuReverseOrder) els.menuReverseOrder.disabled = !ready;
    els.delayInput.disabled = configLocked;
    if (els.saveDelayBtn) els.saveDelayBtn.disabled = configLocked;
    for (const c of els.delayPresetBtns) c.disabled = configLocked;
    for (const b of els.modeSegBtns) b.disabled = configLocked;
    for (const c of els.logLevelChips) c.disabled = configLocked;
    for (const [btn] of els.configSwitchEntries) btn.disabled = configLocked;
    els.btnRestartDaemon.disabled = !ready || locked || disabled;
    els.btnResetConfig.disabled = configLocked;

    const loadMoreBtn = els.appsPagination?.querySelector?.('#apps-load-more') || doc.getElementById('apps-load-more');
    if (loadMoreBtn) loadMoreBtn.disabled = locked;

    for (const sw of els.appsList.querySelectorAll('.switch')) {
      sw.disabled = listsLocked || sw.dataset.lockedDisabled === '1';
    }
    renderConfigActions();
    renderListsActions();
  }

  function switchTab(panelId) {
    if (!els.tabPanels.some(panel => panel.id === panelId)) return;
    const changed = state.activeTab !== panelId;
    state.activeTab = panelId;
    for (const btn of els.tabBtns) {
      const selected = btn.getAttribute('aria-controls') === panelId;
      btn.setAttribute('aria-selected', selected ? 'true' : 'false');
      btn.classList.toggle('is-active', selected);
      btn.tabIndex = selected ? 0 : -1;
    }
    for (const panel of els.tabPanels) {
      panel.hidden = panel.id !== panelId;
    }
    if (panelId === 'panel-apps') {
      if (state.appsNeedRender) renderApps();
      if (changed && state.appsData) startLabelEnrichment(state.appsData.apps);
    } else {
      stopLabelEnrichment();
      if (panelId === 'panel-logs') {
        renderHistoryAndLogs();
        void loadActivity();
      }
    }
  }

  function renderConsole(data) {
    const { daemon, config, whitelist, blacklist } = data;
    const isWhitelist = config.mode === 'whitelist';
    const activeList = isWhitelist ? whitelist : blacklist;

    els.connectionPill.dataset.state = 'ok';
    els.connectionPill.textContent = '已连接';

    if (daemon.disabled) {
      els.statusDot.dataset.state = 'bad';
      if (els.heroCard) els.heroCard.dataset.tone = 'bad';
      els.daemonStatus.textContent = '模块已禁用';
      els.daemonMessage.textContent = '请先在 Root 管理器中启用 SwipeReaper 模块';
    } else if (!daemon.running) {
      els.statusDot.dataset.state = 'bad';
      if (els.heroCard) els.heroCard.dataset.tone = 'bad';
      els.daemonStatus.textContent = '守护未启动';
      els.daemonMessage.textContent = '点击“启动守护”或重启设备后查看事件流';
    } else if (daemon.paused) {
      els.statusDot.dataset.state = 'pending';
      if (els.heroCard) els.heroCard.dataset.tone = 'warn';
      els.daemonStatus.textContent = '监听已暂停';
      els.daemonMessage.textContent = '划卡不会触发自动强停，点击右侧按钮即可恢复';
    } else {
      els.statusDot.dataset.state = 'ok';
      if (els.heroCard) els.heroCard.dataset.tone = 'ok';
      els.daemonStatus.textContent = '监听运行中';
      els.daemonMessage.textContent = `零轮询事件监听 · 划卡后延迟 ${config.delayMs}ms 确认并强停`;
    }

    els.btnPause.textContent = daemon.paused ? '恢复监听' : '暂停监听';
    if (typeof options.describeStatus === 'function') {
      const description = options.describeStatus(data);
      for (const [key, element] of [
        ['connection', els.connectionPill], ['title', els.daemonStatus],
        ['message', els.daemonMessage], ['pauseAction', els.btnPause],
      ]) {
        if (typeof description?.[key] === 'string') element.textContent = description[key];
      }
    }

    if (daemon.running && daemon.pid > 0) {
      els.daemonPid.textContent = `PID ${daemon.pid}`;
      els.daemonPid.hidden = false;
    } else {
      els.daemonPid.hidden = true;
    }
    if (daemon.framework) {
      els.daemonFw.textContent = daemon.framework;
      els.daemonFw.hidden = false;
    }

    els.stopCount.textContent = String(daemon.stopCount ?? 0);
    els.skippedCount.textContent = String(daemon.skippedCount ?? 0);
    els.listCountLabel.textContent = isWhitelist ? '白名单数' : '黑名单数';
    els.listCount.textContent = String(activeList.length);
    els.tabAppsBadge.textContent = String(activeList.length);
    els.tabAppsBadge.hidden = activeList.length === 0;

    const fgLabel = daemon.activeFg ? ` · 前台: ${daemon.activeFg}` : '';
    els.activeModeFoot.textContent = `模式: ${isWhitelist ? '白名单放行' : '黑名单强停'}${fgLabel}`;
    els.updatedAt.textContent = state.lastSyncSec > 0 ? `同步于 ${formatClock(state.lastSyncSec)}` : '已同步';

    const listConfig = state.listsBaseline || config;
    const listWhitelist = listConfig.mode === 'whitelist';
    els.appsListTitle.textContent = listWhitelist ? '白名单豁免范围' : '黑名单强停范围';
    els.appsModeHint.textContent = listWhitelist
      ? listConfig.allowSystemApps
        ? '白名单模式：勾选保护第三方应用，非核心系统应用可加入黑名单强停；更改先入草稿，需点底部「应用更改」保存后生效。'
        : '白名单模式：开启开关的应用划卡放行，其余第三方应用划卡后自动强停；更改先入草稿，需点底部「应用更改」保存后生效。'
      : '黑名单模式：仅勾选加入黑名单的应用会在划卡后被强停，其余应用保留；更改先入草稿，需点底部「应用更改」保存后生效。';

    if (els.manualPkgList && state.lastSyncedMode !== listConfig.mode) {
      els.manualPkgList.value = listConfig.mode;
      state.lastSyncedMode = listConfig.mode;
    }
  }

  function renderPolicy(data) {
    const { daemon } = data;
    const config = state.configDraft || makeConfigDraft(data.config);
    for (const b of els.modeSegBtns) {
      const active = b.dataset.modeOption === config.mode;
      b.classList.toggle('is-active', active);
      b.setAttribute('aria-pressed', active ? 'true' : 'false');
    }
    if (els.delayInput.value !== config.delayMs) els.delayInput.value = config.delayMs;
    for (const c of els.delayPresetBtns) {
      const active = c.dataset.delay === config.delayMs;
      c.classList.toggle('is-active', active);
      c.setAttribute('aria-pressed', active ? 'true' : 'false');
    }
    const switchValues = {
      SKIP_ACTIVE_AUDIO: Boolean(config.skipActiveAudio),
      ALLOW_SYSTEM_APPS: Boolean(config.allowSystemApps),
      PURGE_ON_UNINSTALL: Boolean(config.purgeOnUninstall),
    };
    for (const [btn, key] of els.configSwitchEntries) {
      btn.setAttribute('aria-checked', switchValues[key] ? 'true' : 'false');
    }
    for (const c of els.logLevelChips) {
      const active = c.dataset.logLevel === config.logLevel;
      c.classList.toggle('is-active', active);
      c.setAttribute('aria-pressed', active ? 'true' : 'false');
    }

    const protSig = JSON.stringify([daemon.protectedLauncher || '', daemon.protectedImes || []]);
    if (protSig === state.lastProtectedSig) return;
    state.lastProtectedSig = protSig;

    const protItems = [];
    if (daemon.protectedLauncher) {
      protItems.push({ title: '默认桌面 (Launcher)', pkg: daemon.protectedLauncher });
    }
    for (const ime of daemon.protectedImes || []) {
      protItems.push({ title: '启用输入法 (IME)', pkg: ime });
    }
    if (protItems.length === 0) {
      els.protectedSummary.replaceChildren(createEl(doc, 'p', 'empty-state', '尚未采集到桌面与输入法信息（守护启动后自动更新）。'));
    } else {
      const frag = doc.createDocumentFragment();
      for (const item of protItems) {
        const row = createEl(doc, 'div', 'protected-row');
        row.appendChild(createEl(doc, 'div', 'setting-title', item.title));
        row.appendChild(createEl(doc, 'div', 'pkg-id', item.pkg));
        frag.appendChild(row);
      }
      els.protectedSummary.replaceChildren(frag);
    }
  }

  function renderAppsPagination(shownCount, totalCount) {
    if (!els.appsPagination) return;
    if (totalCount === 0) {
      els.appsPagination.hidden = true;
      els.appsPagination.replaceChildren();
      return;
    }
    els.appsPagination.hidden = false;
    if (totalCount > shownCount) {
      const info = createEl(
        doc,
        'span',
        'apps-count-note',
        `已显示 ${shownCount} / ${totalCount} 个应用（输入关键词检索或点击加载更多）`,
      );
      const moreBtn = createEl(doc, 'button', 'btn btn-tonal btn-sm', `加载更多 (+${Math.min(PAGE_SIZE, totalCount - shownCount)})`);
      moreBtn.type = 'button';
      moreBtn.id = 'apps-load-more';
      moreBtn.disabled = isUiLocked();
      els.appsPagination.replaceChildren(info, moreBtn);
    } else {
      const info = createEl(doc, 'span', 'apps-count-note', `共显示 ${totalCount} 个应用`);
      els.appsPagination.replaceChildren(info);
    }
  }

  function renderApps(force = false) {
    if (state.activeTab !== 'panel-apps' || doc.visibilityState === 'hidden') {
      state.appsNeedRender = true;
      return;
    }
    state.appsNeedRender = false;
    const viewStatus = listsViewStatus();
    const mode = viewStatus?.config?.mode || 'whitelist';
    const allowSys = Boolean(viewStatus?.config?.allowSystemApps);
    const reconciled = reconcileAppsWithStatus(state.appsData, viewStatus);
    const totalSystemCount = reconciled.filter(a => !a.thirdParty).length;

    if (els.appsScopeBar) {
      const hiddenSysActive = !state.showSystemApps && totalSystemCount > 0;
      els.appsScopeBar.hidden = !hiddenSysActive;
      if (els.appsScopeText && hiddenSysActive) {
        els.appsScopeText.textContent = `当前已隐藏 ${totalSystemCount} 个系统应用`;
      }
    }

    if (!state.appsData?.apps && reconciled.length === 0) {
      state.lastAppsSig = '';
      els.appsList.setAttribute('aria-busy', 'false');
      els.appsList.replaceChildren(createEl(doc, 'div', 'card empty-state', '正在读取已安装应用列表，或手动输入包名添加…'));
      renderAppsPagination(0, 0);
      return;
    }

    els.appsList.setAttribute('aria-busy', 'false');
    const visible = filterApps(reconciled, els.appSearch.value, state.appFilter, mode, state.appLabels, {
      showSystemApps: state.showSystemApps,
      sortBy: state.appSortBy,
      reverseOrder: state.appReverseOrder,
    });
    const limit = visible.slice(0, state.appsPageLimit);

    const appsSig = JSON.stringify([
      mode,
      allowSys,
      state.showSystemApps,
      state.appSortBy,
      state.appReverseOrder,
      state.appFilter,
      els.appSearch.value,
      state.appsPageLimit,
      visible.length,
      limit.map(a => {
        const meta = state.appMeta.get(a.pkg);
        return [
          a.pkg,
          a.thirdParty,
          a.whitelisted,
          a.blacklisted,
          a.coreProtected,
          a.defaultLauncher,
          a.activeIme,
          state.listsBaseline && ['whitelist', 'blacklist'].some(key =>
            state.listsBaseline[key].includes(a.pkg) !== state.listsDraft[key].includes(a.pkg)),
          state.appLabels.get(a.pkg) || '',
          meta?.versionName || '',
          meta?.uid ?? '',
        ];
      }),
    ]);
    if (!force && appsSig === state.lastAppsSig) return;
    state.lastAppsSig = appsSig;

    if (visible.length === 0) {
      const emptyMsg = !state.showSystemApps && totalSystemCount > 0
        ? '当前筛选下没有匹配的应用（可尝试开启“系统应用”查看更多）。'
        : '当前筛选条件下没有匹配的应用。';
      els.appsList.replaceChildren(createEl(doc, 'div', 'card empty-state', emptyMsg));
      renderAppsPagination(0, 0);
      return;
    }

    const lockedUi = isListsEditingLocked();
    const canLoadIcons = typeof options.appIconUrl === 'function';
    const frag = doc.createDocumentFragment();
    for (const app of limit) {
      const rowState = resolveAppRowState(app, mode, allowSys, lockedUi);
      const { locked, listKey, checked, actionMode, switchDisabled, ariaLabel } = rowState;
      const meta = state.appMeta.get(app.pkg);
      const label = meta?.label || state.appLabels.get(app.pkg) || app.pkg;
      // The draft overlay makes staged rows look identical to applied ones.
      // Track the per-row divergence so the card and its switch can mark a
      // not-yet-saved state instead of presenting it as active policy.
      const pendingChange = Boolean(state.listsBaseline && ['whitelist', 'blacklist'].some(key =>
        state.listsBaseline[key].includes(app.pkg) !== state.listsDraft[key].includes(app.pkg)));

      const cardClasses = ['pkg-row', 'app-card'];
      if (checked) cardClasses.push('is-enabled');
      if (locked) cardClasses.push('is-locked');
      if (pendingChange) cardClasses.push('is-pending');
      const row = createEl(doc, 'article', cardClasses.join(' '));
      row.dataset.pkg = app.pkg;

      const iconWrap = createEl(doc, 'div', 'app-icon-wrap');
      iconWrap.appendChild(
        createEl(doc, 'span', `app-icon-fallback icon-tone-${getPackageToneIndex(app.pkg)}`, getAppMonogram(label, app.pkg)),
      );
      if (canLoadIcons) {
        const iconUrl = options.appIconUrl(app.pkg);
        if (iconUrl) {
          const img = createEl(doc, 'img', 'app-icon-img');
          img.alt = '';
          img.loading = 'lazy';
          img.decoding = 'async';
          img.src = iconUrl;
          img.addEventListener('load', () => img.classList.add('is-loaded'));
          img.addEventListener('error', () => { img.hidden = true; });
          iconWrap.appendChild(img);
        }
      }
      row.appendChild(iconWrap);

      const main = createEl(doc, 'div', 'pkg-main');
      const titleLine = createEl(doc, 'div', 'pkg-title-line');
      titleLine.appendChild(createEl(doc, 'span', 'pkg-title', label));
      if (meta?.versionName) {
        titleLine.appendChild(createEl(doc, 'span', 'app-ver', `v${meta.versionName}`));
      }
      main.appendChild(titleLine);
      if (label !== app.pkg) {
        main.appendChild(createEl(doc, 'div', 'pkg-id', app.pkg));
      }

      const badges = createEl(doc, 'div', 'pkg-badges');
      if (pendingChange) {
        badges.appendChild(createAppTag(doc, '未应用', 'warn'));
      }
      badges.appendChild(createAppTag(doc, app.thirdParty ? '第三方' : '系统', app.thirdParty ? 'secondary' : 'neutral'));
      if (meta?.uid !== null && meta?.uid !== undefined) {
        badges.appendChild(createAppTag(doc, `UID ${meta.uid}`, 'neutral'));
      }
      if (app.coreProtected) badges.appendChild(createAppTag(doc, '核心保护', 'ok'));
      if (app.defaultLauncher) badges.appendChild(createAppTag(doc, '默认桌面', 'ok'));
      if (app.activeIme) badges.appendChild(createAppTag(doc, '输入法', 'ok'));

      if (locked) {
        if (checked) {
          badges.appendChild(createAppTag(doc, '已列入名单(可点击移出)', 'warn'));
        }
      } else if (mode === 'whitelist') {
        if (app.whitelisted && !app.thirdParty && app.blacklisted) {
          badges.appendChild(createAppTag(doc, '白名单', 'primary'));
          badges.appendChild(createAppTag(doc, '优先放行', 'ok'));
        } else if (app.whitelisted) {
          badges.appendChild(createAppTag(doc, '白名单', 'primary'));
          badges.appendChild(createAppTag(doc, '划卡放行', 'ok'));
        } else if (app.thirdParty) {
          badges.appendChild(createAppTag(doc, '划卡强停', 'warn'));
        } else if (app.blacklisted && allowSys) {
          badges.appendChild(createAppTag(doc, '黑名单', 'tertiary'));
          badges.appendChild(createAppTag(doc, '划卡强停', 'warn'));
        } else if (app.blacklisted) {
          badges.appendChild(createAppTag(doc, '黑名单(需开启系统强停)', 'neutral'));
        } else {
          badges.appendChild(createAppTag(doc, allowSys ? '系统保护' : '需开启系统强停', 'neutral'));
        }
      } else if (app.blacklisted && (app.thirdParty || allowSys)) {
        badges.appendChild(createAppTag(doc, '黑名单', 'tertiary'));
        badges.appendChild(createAppTag(doc, '划卡强停', 'warn'));
      } else if (app.blacklisted) {
        badges.appendChild(createAppTag(doc, '需开启系统强停', 'neutral'));
      } else {
        badges.appendChild(createAppTag(doc, '保留后台', 'neutral'));
      }
      main.appendChild(badges);

      const sw = createEl(doc, 'button', 'switch');
      sw.type = 'button';
      sw.setAttribute('role', 'switch');
      sw.setAttribute('aria-checked', checked ? 'true' : 'false');
      sw.setAttribute('aria-label', ariaLabel);
      sw.dataset.pkg = app.pkg;
      sw.dataset.listKey = listKey;
      sw.dataset.actionMode = actionMode;
      sw.dataset.lockedReason = locked ? 'protected' : (!app.thirdParty && mode === 'whitelist' && !allowSys && !checked ? 'system-off' : '');
      sw.dataset.lockedDisabled = (locked ? !checked : (!app.thirdParty && mode === 'whitelist' && !allowSys && !checked)) ? '1' : '0';
      sw.disabled = switchDisabled;

      const track = createEl(doc, 'span', 'switch-track');
      track.appendChild(createEl(doc, 'span', 'switch-thumb'));
      sw.appendChild(track);

      row.appendChild(main);
      row.appendChild(sw);
      frag.appendChild(row);
    }

    els.appsList.replaceChildren(frag);
    renderAppsPagination(limit.length, visible.length);
  }

  function renderHistoryAndLogs() {
    if (state.activeTab !== 'panel-logs' || doc.visibilityState === 'hidden') return;
    const data = state.activity;
    if (!data) {
      const message = state.activityError ? `读取失败：${state.activityError}` : '正在读取记录与日志…';
      els.historyCount.textContent = message;
      els.logCount.textContent = message;
      return;
    }
    const history = data.history || [];
    els.historyCount.textContent = `最近 ${history.length} 条划卡事件`;
    const histSig = JSON.stringify([history, history.map(r => state.appLabels.get(r.pkg) || '')]);
    if (histSig !== state.lastHistorySig) {
      state.lastHistorySig = histSig;
      const prevHistScroll = els.historyList.scrollTop || 0;
      if (history.length === 0) {
        els.historyList.replaceChildren(createEl(doc, 'p', 'empty-state', '暂无划卡触发记录。'));
      } else {
        const frag = doc.createDocumentFragment();
        for (let i = history.length - 1; i >= 0; i -= 1) {
          const rec = history[i];
          const row = createEl(doc, 'div', 'history-row');
          const top = createEl(doc, 'div', 'history-top');
          const label = state.appLabels.get(rec.pkg) || rec.pkg;
          top.appendChild(createEl(doc, 'span', 'history-pkg', label === rec.pkg ? rec.pkg : `${label} (${rec.pkg})`));
          const meta = formatOutcome(rec.outcome, rec.detail);
          top.appendChild(createPill(doc, meta.label, meta.tone));
          row.appendChild(top);
          row.appendChild(createEl(doc, 'div', 'history-meta mono', `${rec.time || '—'} · 原因: ${rec.reason || 'removeTask'}`));
          frag.appendChild(row);
        }
        els.historyList.replaceChildren(frag);
      }
      if (prevHistScroll > 0) els.historyList.scrollTop = prevHistScroll;
    }

    const rawLogs = data.logs || [];
    const alertCount = rawLogs.filter(l => LOG_ALERT_RE.test(l)).length;
    els.tabLogsBadge.textContent = String(alertCount);
    els.tabLogsBadge.hidden = alertCount === 0;
    els.tabLogsBadge.classList.toggle('has-alert', alertCount > 0);

    const visible = filterLogs(rawLogs, els.logSearch.value, els.logErrorsOnly.checked);
    const filtering = Boolean(els.logSearch.value.trim()) || els.logErrorsOnly.checked;
    els.logCount.textContent = filtering
      ? `匹配 ${visible.length} / 最近 ${rawLogs.length} 条日志`
      : `最近 ${rawLogs.length} 条日志（展示最近 150 条 · 512KB 自动截断）`;

    const logsSig = JSON.stringify([rawLogs, els.logSearch.value, els.logErrorsOnly.checked]);
    if (logsSig === state.lastLogsSig) return;
    state.lastLogsSig = logsSig;

    const prevLogScroll = els.logs.scrollTop || 0;
    if (rawLogs.length === 0) {
      els.logs.replaceChildren(createEl(doc, 'p', 'empty-state', '暂无守护进程日志。'));
    } else if (visible.length === 0) {
      els.logs.replaceChildren(createEl(doc, 'p', 'empty-state', '当前过滤条件下没有匹配的日志。'));
    } else {
      const frag = doc.createDocumentFragment();
      for (const line of visible) {
        const lvl = classifyLogLine(line);
        const cls = lvl === 'error' ? 'log-entry is-error' : lvl === 'warn' ? 'log-entry is-warn' : 'log-entry';
        frag.appendChild(createEl(doc, 'div', cls, line));
      }
      els.logs.replaceChildren(frag);
    }
    if (prevLogScroll > 0) els.logs.scrollTop = prevLogScroll;
  }

  function renderAll(data) {
    renderConsole(data);
    renderPolicy(data);
    renderApps();
    renderHistoryAndLogs();
    renderConfigActions();
    renderListsActions();
  }

  function stopLabelEnrichment() {
    if (labelAbortController) labelAbortController.abort();
    labelAbortController = null;
    clearTimeout(labelRenderTimer);
    labelRenderTimer = null;
  }

  function startLabelEnrichment(appsList) {
    stopLabelEnrichment();
    if (destroyed || state.activeTab !== 'panel-apps' || doc.visibilityState === 'hidden') return;
    const ctrl = typeof AbortController === 'function' ? new AbortController() : { aborted: false, abort() { this.aborted = true; } };
    labelAbortController = ctrl;
    const signal = ctrl.signal || ctrl;

    // Prioritize third-party packages first so visible cards resolve icons/labels immediately.
    const sorted = [...appsList].sort((a, b) => (a.thirdParty === b.thirdParty ? 0 : a.thirdParty ? -1 : 1));
    const pkgNames = sorted.map(a => a.pkg);

    void enrichAppMeta(pkgNames, {
      existingMeta: state.appMeta,
      signal,
      onBatch(batchMeta) {
        if (destroyed || signal.aborted) return;
        for (const [k, meta] of batchMeta.entries()) {
          state.appMeta.set(k, meta);
          if (meta.label) state.appLabels.set(k, meta.label);
        }
        state.appsNeedRender = true;
        // Coalesce nearby metadata batches instead of rebuilding 200 cards for
        // every native call. Hidden pages are refreshed only when shown again.
        if (labelRenderTimer === null) {
          labelRenderTimer = setTimeout(() => {
            labelRenderTimer = null;
            if (!destroyed && !signal.aborted) renderApps();
          }, 32);
        }
      },
    });
  }

  async function loadActivity({ force = false } = {}) {
    if (destroyed || !state.status || state.activityLoading) return false;
    if (!force && state.activity && nowFn() - state.lastActivitySec < 15) return true;
    state.activityLoading = true;
    state.activityError = '';
    const commitSeq = state.activityCommitSeq;
    renderHistoryAndLogs();
    try {
      await yieldToUi();
      if (destroyed || state.activeTab !== 'panel-logs') return false;
      const data = await apiCall('activity');
      if (destroyed || commitSeq !== state.activityCommitSeq) return false;
      state.activity = data;
      state.lastActivitySec = nowFn();
      if (errorOwner === 'activity') setError('');
      return true;
    } catch (error) {
      if (!destroyed && commitSeq === state.activityCommitSeq) {
        state.activityError = error?.message || '读取记录与日志失败';
        if (state.activeTab === 'panel-logs') setError(state.activityError, 'activity');
      }
      return false;
    } finally {
      state.activityLoading = false;
      if (!destroyed) renderHistoryAndLogs();
    }
  }

  async function loadAppsList({ silent = false, refreshMeta = false } = {}) {
    if (destroyed || state.appsLoading) return false;
    state.appsLoading = true;
    updateControlsAvailability();
    try {
      await yieldToUi();
      if (destroyed) return false;
      const appsRes = await apiCall('apps');
      if (destroyed) return false;
      state.appsData = appsRes;
      // Explicit refresh must observe upgraded/reinstalled packages; ordinary
      // policy changes can reuse metadata while evicting packages no longer listed.
      const listedPackages = new Set(appsRes.apps.map(app => app.pkg));
      for (const cache of [state.appMeta, state.appLabels]) {
        for (const pkg of cache.keys()) {
          if (refreshMeta || !listedPackages.has(pkg)) cache.delete(pkg);
        }
      }
      state.lastAppsSig = '';
      renderApps(true);
      renderHistoryAndLogs();
      startLabelEnrichment(appsRes.apps);
      return true;
    } catch (err) {
      if (destroyed) return false;
      if (!silent || !state.appsData) {
        const msg = err?.message || '读取应用列表失败';
        setError(msg);
        if (!silent) showToast(msg, 'error');
      }
      return false;
    } finally {
      state.appsLoading = false;
      updateControlsAvailability();
    }
  }

  async function syncStatus({ silent = false, withApps = false, refreshMeta = false, throwOnError = false, replaceDraft = false, draftVersion, replaceLists = false, listsDraftVersion } = {}) {
    if (destroyed || state.syncInFlight) return false;
    if (silent && (state.busy || state.applyingConfig || state.applyingLists || state.refreshingConfig || state.refreshingLists || state.appsLoading)) return false;
    const commitSeq = state.policyCommitSeq;
    const listsCommitSeq = state.listsCommitSeq;
    state.syncInFlight = true;
    if (!silent) state.syncing = true;
    updateControlsAvailability();
    let syncOk = false;
    try {
      await yieldToUi();
      if (destroyed) return false;
      const data = await apiCall('status-lite');
      if (destroyed) return false;
      const accepted = acceptStatus(data, { replaceDraft, draftVersion, commitSeq, replaceLists, listsDraftVersion, listsCommitSeq });
      state.lastSyncSec = nowFn();
      setError('');
      renderAll(accepted);
      syncOk = true;
    } catch (err) {
      if (destroyed) return false;
      const msg = err?.message || '读取模块状态失败';
      if (silent && state.status && msg.includes('仍在执行')) return false;
      els.connectionPill.dataset.state = 'error';
      els.connectionPill.textContent = '连接异常';
      if (!state.status) {
        els.statusDot.dataset.state = 'bad';
        if (els.heroCard) els.heroCard.dataset.tone = 'bad';
        els.daemonStatus.textContent = '无法连接模块';
        els.daemonMessage.textContent = msg;
      }
      setError(msg);
      if (throwOnError) throw err;
    } finally {
      state.syncInFlight = false;
      if (!silent) state.syncing = false;
      updateControlsAvailability();
    }
    if (syncOk && withApps && !destroyed && !state.syncInFlight) {
      const appsOk = await loadAppsList({ silent, refreshMeta });
      if (!appsOk && throwOnError && !state.appsData) {
        throw new Error('刷新应用列表失败');
      }
    }
    if (syncOk && !destroyed && state.activeTab === 'panel-logs') {
      void loadActivity({ force: !silent });
    }
    return syncOk;
  }

  async function runAction(actionFn, successToast, refreshApps = false) {
    if (isUiLocked()) return null;
    state.busy = true;
    updateControlsAvailability();
    try {
      const res = await actionFn();
      setError('');
      await syncStatus({ withApps: refreshApps, throwOnError: true });
      const msg = typeof successToast === 'function' ? successToast(res) : successToast;
      if (msg) showToast(msg, 'ok');
      return res;
    } catch (err) {
      const msg = err?.message || '操作失败';
      setError(msg);
      showToast(msg, 'error');
      return null;
    } finally {
      state.busy = false;
      updateControlsAvailability();
    }
  }

  function resetClearArm() {
    state.clearArmed = false;
    clearTimeout(clearArmTimer);
    els.clearLogsBtn.textContent = '清空';
    if (els.clearHint) els.clearHint.hidden = true;
  }

  // Event wiring
  if (els.themeBtn) {
    els.themeBtn.addEventListener('click', () => {
      const order = ['auto', 'light', 'dark'];
      const next = order[(order.indexOf(state.themePref) + 1) % order.length];
      saveThemePref(next);
      applyTheme(true);
    });
  }
  for (const seg of els.themeSegBtns) {
    seg.addEventListener('click', () => {
      const opt = seg.dataset?.themeOption;
      if (VALID_THEME_PREFS.has(opt)) {
        saveThemePref(opt);
        applyTheme(true);
      }
    });
  }

  els.refreshBtn.addEventListener('click', () => {
    if (!isUiLocked()) void syncStatus({ withApps: true, refreshMeta: true });
  });
  els.refreshConfigBtn?.addEventListener('click', requestConfigRefresh);
  els.cancelConfigRefreshBtn?.addEventListener('click', resetConfigRefreshArm);
  els.applyConfigBtn?.addEventListener('click', applyConfigDraft);
  els.refreshListsBtn?.addEventListener('click', requestListsRefresh);
  els.cancelListsRefreshBtn?.addEventListener('click', resetListsRefreshArm);
  els.applyListsBtn?.addEventListener('click', applyListsDraft);
  els.listsPending?.addEventListener('click', event => {
    const button = event.target?.closest?.('[data-undo-selected]');
    if (!button || button.disabled) return;
    stageListEntry(button.dataset.listKey, button.dataset.pkg, button.dataset.undoSelected === 'true');
  });
  els.reloadAppsBtn.addEventListener('click', () => {
    setMenuOpen(false);
    loadAppsList({ silent: false, refreshMeta: true });
  });
  els.btnStart.addEventListener('click', () => runAction(() => apiCall('start-daemon'), '守护进程已启动'));
  els.btnPause.addEventListener('click', () =>
    runAction(() => apiCall('set-paused', String(!state.status?.daemon?.paused)), res => res?.message || '已更新监听状态'),
  );
  els.btnRestartDaemon.addEventListener('click', () => runAction(() => apiCall('restart-daemon'), '守护进程已重启'));

  if (els.toggleShowSystem) {
    els.toggleShowSystem.addEventListener('click', () => {
      if (!state.status) return;
      setShowSystemApps(!state.showSystemApps, { announce: true });
    });
  }
  if (els.btnRevealSystem) {
    els.btnRevealSystem.addEventListener('click', () => {
      if (!state.status) return;
      setShowSystemApps(true, { announce: true });
    });
  }
  if (els.menuShowSystem) {
    els.menuShowSystem.addEventListener('click', () => {
      if (!state.status) return;
      setShowSystemApps(!state.showSystemApps, { announce: true });
    });
  }
  if (els.menuReverseOrder) {
    els.menuReverseOrder.addEventListener('click', () => {
      state.appReverseOrder = !state.appReverseOrder;
      state.appsPageLimit = PAGE_SIZE;
      syncToolbarOptionsUi();
      renderApps(true);
    });
  }
  for (const btn of els.sortOptionBtns) {
    btn.addEventListener('click', () => {
      const opt = btn.dataset?.sortOption;
      if (!VALID_SORT_MODES.has(opt)) return;
      state.appSortBy = opt;
      state.appsPageLimit = PAGE_SIZE;
      syncToolbarOptionsUi();
      renderApps(true);
    });
  }
  if (els.menuToggleManual && els.manualPkgWrap) {
    els.menuToggleManual.addEventListener('click', () => {
      state.manualPkgOpen = !state.manualPkgOpen;
      els.manualPkgWrap.hidden = !state.manualPkgOpen;
      els.menuToggleManual.setAttribute('aria-expanded', state.manualPkgOpen ? 'true' : 'false');
      setMenuOpen(false);
    });
  }
  if (els.btnAppsMenu && els.appsOptionsMenu) {
    els.btnAppsMenu.addEventListener('click', ev => {
      ev.stopPropagation?.();
      if (!state.status) return;
      setMenuOpen(!state.menuOpen);
    });
  }

  els.appSearch.addEventListener('input', () => {
    state.appsPageLimit = PAGE_SIZE;
    if (els.appSearchClear) els.appSearchClear.hidden = !els.appSearch.value;
    clearTimeout(appSearchTimer);
    if (!els.appSearch.value) {
      renderApps();
      return;
    }
    appSearchTimer = setTimeout(() => renderApps(), 120);
  });
  if (els.appSearchClear) {
    els.appSearchClear.addEventListener('click', () => {
      clearTimeout(appSearchTimer);
      els.appSearch.value = '';
      els.appSearchClear.hidden = true;
      state.appsPageLimit = PAGE_SIZE;
      renderApps();
    });
  }

  for (const chip of els.appFilterChips) {
    chip.addEventListener('click', () => {
      state.appFilter = chip.dataset.appFilter || 'all';
      state.appsPageLimit = PAGE_SIZE;
      for (const c of els.appFilterChips) {
        const active = c === chip;
        c.classList.toggle('is-active', active);
        c.setAttribute('aria-pressed', active ? 'true' : 'false');
      }
      renderApps();
    });
  }

  if (els.appsPagination) {
    els.appsPagination.addEventListener('click', ev => {
      const btn = ev.target?.closest?.('#apps-load-more') || (ev.target?.id === 'apps-load-more' ? ev.target : null);
      if (!btn || btn.disabled) return;
      state.appsPageLimit += PAGE_SIZE;
      renderApps();
    });
  }

  els.manualPkgForm.addEventListener('submit', ev => {
    ev.preventDefault();
    if (!state.status || isListsEditingLocked()) return;
    const pkg = els.manualPkgInput.value.trim();
    if (!isValidPackageName(pkg)) {
      showToast('请输入合法的 Android 包名（如 com.tencent.mm）', 'error');
      return;
    }
    const daemon = state.status?.daemon;
    const isDynamicProtected =
      (daemon?.protectedLauncher && daemon.protectedLauncher === pkg) ||
      (Array.isArray(daemon?.protectedImes) && daemon.protectedImes.includes(pkg));
    if (isCoreProtectedPackage(pkg) || isDynamicProtected) {
      showToast('该应用属于核心系统/桌面/输入法/Root 保护组件，禁止加入名单', 'error');
      return;
    }
    const selectedList = els.manualPkgList?.value;
    const targetList = ['whitelist', 'blacklist'].includes(selectedList)
      ? selectedList
      : (state.listsBaseline?.mode || 'whitelist');
    if (stageListEntry(targetList, pkg, true)) {
      els.manualPkgInput.value = '';
      showToast(`已暂存 ${pkg}，点击底部“应用更改”后保存`);
    }
  });

  els.appsList.addEventListener('click', ev => {
    const directSw = ev.target?.closest?.('.switch');
    const card = directSw ? null : ev.target?.closest?.('.app-card');
    const sw = directSw || card?.querySelector?.('.switch') || null;
    if (!sw || isListsEditingLocked()) return;
    if (sw.disabled) {
      if (sw.dataset.lockedReason === 'protected') {
        showToast('该应用受核心/桌面/输入法保护，不可强停', 'error');
      } else if (sw.dataset.lockedReason === 'system-off') {
        showToast('请先开启“允许强停黑名单系统应用”后再勾选系统应用');
      }
      return;
    }
    const pkg = sw.dataset.pkg;
    const listKey = sw.dataset.listKey || 'whitelist';
    if (!pkg) return;
    stageListEntry(listKey, pkg, sw.dataset.actionMode !== 'remove');
  });

  for (const button of els.modeSegBtns) {
    button.addEventListener('click', () => {
      const mode = button.dataset.modeOption;
      if (mode === 'whitelist' || mode === 'blacklist') updateConfigDraft('mode', mode);
    });
  }

  function stageDelay(input) {
    if (!input) return;
    updateConfigDraft('delayMs', input.value);
  }
  for (const input of [els.delayInput]) {
    input?.addEventListener('input', () => stageDelay(input));
    input?.addEventListener('change', () => stageDelay(input));
  }
  els.delayForm.addEventListener('submit', event => {
    event.preventDefault();
    stageDelay(els.delayInput);
    const info = draftInfo();
    if (info.error) setConfigNotice(info.error, 'bad');
  });
  for (const button of els.delayPresetBtns) {
    button.addEventListener('click', () => updateConfigDraft('delayMs', button.dataset.delay));
  }

  const draftConfigKeys = {
    SKIP_ACTIVE_AUDIO: 'skipActiveAudio',
    ALLOW_SYSTEM_APPS: 'allowSystemApps',
    PURGE_ON_UNINSTALL: 'purgeOnUninstall',
  };
  for (const [button, key] of els.configSwitchEntries) {
    button.addEventListener('click', () => {
      const field = draftConfigKeys[key];
      if (field && state.configDraft) updateConfigDraft(field, !state.configDraft[field]);
    });
  }
  for (const button of els.logLevelChips) {
    button.addEventListener('click', () => {
      const level = button.dataset.logLevel;
      if (['warn', 'info', 'debug'].includes(level)) updateConfigDraft('logLevel', level);
    });
  }

  els.logSearch.addEventListener('input', () => {
    clearTimeout(logSearchTimer);
    if (!els.logSearch.value) {
      renderHistoryAndLogs();
      return;
    }
    logSearchTimer = setTimeout(() => {
      renderHistoryAndLogs();
    }, 120);
  });
  els.logErrorsOnly.addEventListener('change', () => renderHistoryAndLogs());

  els.copyLogsBtn.addEventListener('click', async () => {
    const lines = filterLogs(state.activity?.logs || [], els.logSearch.value, els.logErrorsOnly.checked);
    if (lines.length === 0) {
      showToast('暂无可复制的日志', 'error');
      return;
    }
    try {
      if (typeof options.showLogsText !== 'function') throw new Error('当前环境不支持日志文本操作');
      const notice = await options.showLogsText(doc, lines.join('\n'));
      showToast(typeof notice === 'string' ? notice : '已复制 ' + lines.length + ' 条日志', 'ok');
    } catch (err) {
      showToast(err?.message || '复制失败', 'error');
    }
  });

  els.clearLogsBtn.addEventListener('click', async () => {
    if (!state.status || isUiLocked()) return;
    if (!state.clearArmed) {
      state.clearArmed = true;
      els.clearLogsBtn.textContent = '确认清空';
      if (els.clearHint) els.clearHint.hidden = false;
      clearArmTimer = setTimeout(resetClearArm, 4000);
      return;
    }
    await runAction(async () => {
      const result = await apiCall('clear-logs');
      // A confirmed clear invalidates any older in-flight activity snapshot.
      state.activityCommitSeq += 1;
      state.activity = { ok: true, history: [], logs: [] };
      state.lastActivitySec = 0;
      renderHistoryAndLogs();
      return result;
    }, '已清空日志与记录');
    resetClearArm();
  });

  els.btnResetConfig.addEventListener('click', () => {
    if (!state.configDraft || state.applyingConfig) return;
    state.configDraft = makeConfigDraft(DEFAULT_CONFIG);
    state.draftVersion += 1;
    resetConfigRefreshArm();
    if (!state.configConflict) setConfigNotice('默认策略已暂存，点击“应用更改”后保存');
    if (state.status) renderPolicy(state.status);
    updateControlsAvailability();
  });

  for (let idx = 0; idx < els.tabBtns.length; idx += 1) {
    const btn = els.tabBtns[idx];
    btn.addEventListener('click', () => switchTab(btn.getAttribute('aria-controls')));
    btn.addEventListener('keydown', ev => {
      let nextIdx = -1;
      if (ev.key === 'ArrowRight') nextIdx = (idx + 1) % els.tabBtns.length;
      else if (ev.key === 'ArrowLeft') nextIdx = (idx - 1 + els.tabBtns.length) % els.tabBtns.length;
      else if (ev.key === 'Home') nextIdx = 0;
      else if (ev.key === 'End') nextIdx = els.tabBtns.length - 1;
      if (nextIdx < 0) return;
      ev.preventDefault();
      const nextBtn = els.tabBtns[nextIdx];
      nextBtn.focus();
      switchTab(nextBtn.getAttribute('aria-controls'));
    });
  }

  function stopPolling() {
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  function startPolling() {
    if (destroyed || autoPollMs <= 0 || pollTimer !== null) return;
    if (doc.visibilityState === 'hidden') return;
    pollTimer = setInterval(() => {
      if (doc.visibilityState !== 'hidden') syncStatus({ silent: true });
    }, autoPollMs);
  }

  const onVisibilityChange = () => {
    if (destroyed) return;
    if (doc.visibilityState === 'hidden') {
      stopPolling();
      stopLabelEnrichment();
    } else {
      startPolling();
      if (state.activeTab === 'panel-apps') {
        if (state.appsNeedRender) renderApps();
        if (state.appsData) startLabelEnrichment(state.appsData.apps);
      } else if (state.activeTab === 'panel-logs') {
        renderHistoryAndLogs();
      }
      syncStatus({ silent: true });
    }
  };
  const onDocClickForMenu = ev => {
    if (!state.menuOpen) return;
    if (ev.target?.closest?.('#apps-options-menu') || ev.target?.closest?.('#btn-apps-menu')) return;
    setMenuOpen(false);
  };
  const onDocKeyDownForMenu = ev => {
    if (state.menuOpen && ev.key === 'Escape') {
      setMenuOpen(false);
    }
  };
  if (typeof doc.addEventListener === 'function') {
    doc.addEventListener('visibilitychange', onVisibilityChange);
    doc.addEventListener('click', onDocClickForMenu);
    doc.addEventListener('keydown', onDocKeyDownForMenu);
  }

  let mediaQuery = null;
  let onMediaChange = null;
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    try {
      mediaQuery = window.matchMedia('(prefers-color-scheme: dark)');
      onMediaChange = () => {
        if (destroyed) return;
        state.mediaLiveChanged = true;
        applyTheme(false);
      };
      if (typeof mediaQuery.addEventListener === 'function') {
        mediaQuery.addEventListener('change', onMediaChange);
      } else if (typeof mediaQuery.addListener === 'function') {
        mediaQuery.addListener(onMediaChange);
      }
    } catch {
      mediaQuery = null;
    }
  }

  loadShowSystemPref();
  syncToolbarOptionsUi();
  loadThemePref();
  applyTheme(false);
  updateControlsAvailability();
  startPolling();
  syncStatus({ withApps: true });

  return {
    syncStatus,
    switchTab,
    destroy() {
      destroyed = true;
      stopPolling();
      clearTimeout(clearArmTimer);
      clearTimeout(configRefreshArmTimer);
      clearTimeout(listsRefreshArmTimer);
      clearTimeout(toastTimer);
      clearTimeout(appSearchTimer);
      clearTimeout(logSearchTimer);
      stopLabelEnrichment();
      if (typeof doc.removeEventListener === 'function') {
        doc.removeEventListener('visibilitychange', onVisibilityChange);
        doc.removeEventListener('click', onDocClickForMenu);
        doc.removeEventListener('keydown', onDocKeyDownForMenu);
      }
      if (mediaQuery && onMediaChange) {
        try {
          if (typeof mediaQuery.removeEventListener === 'function') {
            mediaQuery.removeEventListener('change', onMediaChange);
          } else if (typeof mediaQuery.removeListener === 'function') {
            mediaQuery.removeListener(onMediaChange);
          }
        } catch {
          // Ignore cleanup errors.
        }
      }
    },
  };
}
