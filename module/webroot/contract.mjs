// SPDX-License-Identifier: AGPL-3.0-only
// Shared validation and UI scheduling. No native bridge or host IO.
// See LICENSE and LICENSE-ADDITIONAL_TERMS-zh-CN.md.

const VALID_PKG_RE = /^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$/;

const CORE_PROTECTED_EXACT = new Set([
  'android',
  'com.android.systemui',
  'com.android.phone',
  'com.android.settings',
  'com.google.android.gms',
  'com.android.shell',
  'com.android.nfc',
  'com.android.bluetooth',
  'com.android.se',
  'com.android.networkstack',
  'com.android.permissioncontroller',
  'com.google.android.permissioncontroller',
  'com.android.packageinstaller',
  'com.google.android.packageinstaller',
  'com.topjohnwu.magisk',
  'io.github.vvb2060.magisk',
  'io.github.huskydg.magisk',
  'me.weishu.kernelsu',
  'com.rifsxd.ksunext',
  'com.sukisu.ultra',
  'com.resukisu.ultra',
  'com.resukisu.resukisu',
  'me.bmax.apatch',
  'com.dergoogler.mmrl',
  'com.dergoogler.mmrl.wx',
  'io.github.a13e300.ksuwebui',
  'org.lsposed.manager',
]);

const CORE_PROTECTED_PREFIXES = [
  'com.android.providers.',
  'com.android.server.',
  'com.android.internal.',
  'com.google.android.providers.',
];

export function isValidPackageName(pkg) {
  return typeof pkg === 'string' && pkg.length <= 255 && VALID_PKG_RE.test(pkg);
}

export function isCoreProtectedPackage(pkg) {
  if (typeof pkg !== 'string' || !pkg) return false;
  if (CORE_PROTECTED_EXACT.has(pkg)) return true;
  return CORE_PROTECTED_PREFIXES.some(prefix => pkg.startsWith(prefix));
}

export const CONFIG_KEYS = Object.freeze([
  'mode', 'delayMs', 'skipActiveAudio', 'allowSystemApps', 'purgeOnUninstall', 'logLevel',
]);

export function validateConfig(config) {
  if (!config || typeof config !== 'object' || Array.isArray(config)
      || Object.keys(config).length !== CONFIG_KEYS.length
      || !CONFIG_KEYS.every(key => Object.prototype.hasOwnProperty.call(config, key))) {
    throw new Error('配置格式不正确，请检查六项策略设置');
  }
  // Snapshot each input once before validation; later serialization uses only
  // these checked primitive values, never caller-provided getters/coercion.
  const values = Object.fromEntries(CONFIG_KEYS.map(key => [key, config[key]]));
  if (!['whitelist', 'blacklist'].includes(values.mode)
      || !Number.isInteger(values.delayMs) || values.delayMs < 100 || values.delayMs > 30000
      || typeof values.skipActiveAudio !== 'boolean'
      || typeof values.allowSystemApps !== 'boolean'
      || typeof values.purgeOnUninstall !== 'boolean'
      || !['warn', 'info', 'debug'].includes(values.logLevel)) {
    throw new Error('配置格式不正确，请检查六项策略设置');
  }
  return values;
}

export function getConfigRevision(config) {
  const c = validateConfig(config);
  return `v1:${c.mode}:${c.delayMs}:${c.skipActiveAudio}:${c.allowSystemApps}:${c.purgeOnUninstall}:${c.logLevel}`;
}

export function validateConfigSnapshot(data) {
  const config = validateConfig(data?.config);
  if (typeof data.configRevision !== 'string' || data.configRevision !== getConfigRevision(config)) {
    throw new Error('配置快照与版本不一致，请刷新后重试');
  }
  return { config, configRevision: data.configRevision };
}

export function validateLists(lists, { bounded = true } = {}) {
  if (!lists || typeof lists !== 'object' || Array.isArray(lists)
      || Object.keys(lists).length !== 2
      || !['whitelist', 'blacklist'].every(key => Object.prototype.hasOwnProperty.call(lists, key))) {
    throw new Error('应用名单格式不正确');
  }
  const values = {};
  for (const key of ['whitelist', 'blacklist']) {
    const items = lists[key];
    if (!Array.isArray(items)) throw new Error('应用名单格式不正确');
    const length = items.length;
    if (!Number.isInteger(length) || length < 0 || (bounded && length > 1024)) {
      throw new Error('应用名单格式不正确，每份名单最多 1024 项');
    }
    // Read each slot once into an ordinary dense array. Array holes and values
    // returned differently by getters cannot skip validation or reach the shell.
    const copy = [];
    for (let i = 0; i < length; i += 1) copy.push(items[i]);
    if (!copy.every(isValidPackageName)) throw new Error('应用名单包含无效包名');
    copy.sort();
    if (new Set(copy).size !== copy.length || (bounded && copy.join(',').length > 16384)) {
      throw new Error('应用名单含重复项或超过长度限制');
    }
    values[key] = copy;
  }
  return values;
}

export function validateListsSnapshot(data, options) {
  const mode = data?.mode;
  const allowSystemApps = data?.allowSystemApps;
  if (!['whitelist', 'blacklist'].includes(mode) || typeof allowSystemApps !== 'boolean') {
    throw new Error('名单策略快照格式不正确');
  }
  return { mode, allowSystemApps, ...validateLists({ whitelist: data.whitelist, blacklist: data.blacklist }, options) };
}

export function validateStatusLite(data) {
  if (
    !data ||
    data.ok !== true ||
    !data.daemon ||
    typeof data.daemon.running !== 'boolean' ||
    typeof data.daemon.paused !== 'boolean' ||
    !Number.isFinite(data.daemon.pid) ||
    (data.daemon.disabled !== undefined && typeof data.daemon.disabled !== 'boolean') ||
    (data.daemon.protectedImes !== undefined &&
      (!Array.isArray(data.daemon.protectedImes) ||
        !data.daemon.protectedImes.every(x => typeof x === 'string'))) ||
    !data.config ||
    !['whitelist', 'blacklist'].includes(data.config.mode) ||
    !Number.isInteger(data.config.delayMs) ||
    (data.config.skipActiveAudio !== undefined && typeof data.config.skipActiveAudio !== 'boolean') ||
    (data.config.allowSystemApps !== undefined && typeof data.config.allowSystemApps !== 'boolean') ||
    (data.config.purgeOnUninstall !== undefined && typeof data.config.purgeOnUninstall !== 'boolean') ||
    (data.config.logLevel !== undefined && !['warn', 'info', 'debug'].includes(data.config.logLevel)) ||
    !Array.isArray(data.whitelist) ||
    !data.whitelist.every(x => typeof x === 'string') ||
    !Array.isArray(data.blacklist) ||
    !data.blacklist.every(x => typeof x === 'string')
  ) {
    throw new Error('模块状态格式不正确，请确认模块安装完整');
  }
  validateConfigSnapshot(data);
  validateListsSnapshot({ ...data.config, whitelist: data.whitelist, blacklist: data.blacklist }, { bounded: false });
  return data;
}

export function validateActivity(data) {
  if (!data || data.ok !== true
      || !Array.isArray(data.history)
      || !data.history.every(item => item && typeof item === 'object' && typeof item.pkg === 'string')
      || !Array.isArray(data.logs)
      || !data.logs.every(line => typeof line === 'string')) {
    throw new Error('事件与日志格式不正确，请确认模块安装完整');
  }
  return data;
}

export function validateStatus(data) {
  validateStatusLite(data);
  validateActivity(data);
  return data;
}

export function validateApps(data) {
  if (!data || data.ok !== true || !Array.isArray(data.apps)) {
    throw new Error('应用列表格式不正确');
  }
  for (const app of data.apps) {
    if (
      !app ||
      typeof app.pkg !== 'string' ||
      typeof app.thirdParty !== 'boolean' ||
      typeof app.whitelisted !== 'boolean' ||
      typeof app.blacklisted !== 'boolean'
    ) {
      throw new Error('应用条目格式异常');
    }
  }
  return data;
}

export function yieldToUi() {
  // A Promise/microtask alone does not let a WebView paint before a blocking
  // JavascriptInterface call. Run the next bridge task after a frame instead.
  if (typeof globalThis.requestAnimationFrame !== 'function'
      || globalThis.document?.visibilityState === 'hidden') {
    return new Promise(resolve => setTimeout(resolve, 0));
  }
  return new Promise(resolve => {
    let frame;
    let task;
    let finished = false;
    const finish = () => {
      if (finished) return;
      finished = true;
      clearTimeout(fallback);
      clearTimeout(task);
      if (frame !== undefined && typeof globalThis.cancelAnimationFrame === 'function') {
        globalThis.cancelAnimationFrame(frame);
      }
      resolve();
    };
    // A visibility change must not strand a request in a suspended rAF queue.
    const fallback = setTimeout(finish, 50);
    frame = globalThis.requestAnimationFrame(() => { task = setTimeout(finish, 0); });
  });
}
