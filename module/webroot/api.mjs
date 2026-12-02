import { exec, getPackagesInfo, pm } from './vendor/kernelsu.mjs';

const CONTROL = '/system/bin/sh /data/adb/modules/swipereaper/control.sh';
const VALID_PKG_RE = /^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$/;
const VALID_SIMPLE_CMDS = new Set([
  'status',
  'apps',
  'toggle-pause',
  'start-daemon',
  'restart-daemon',
  'clear-logs',
  'reset-config',
]);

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

// Strict command allowlist: no free-form arguments reach the root shell bridge.
export function buildCommand(command, args = []) {
  if (typeof command !== 'string' || !Array.isArray(args)) {
    throw new Error('无效的操作或参数');
  }
  if (VALID_SIMPLE_CMDS.has(command) && args.length === 0) {
    return `${CONTROL} ${command}`;
  }
  if (command === 'set-paused' && args.length === 1) {
    const paused = String(args[0]);
    if (paused === 'true' || paused === 'false') {
      return `${CONTROL} set-paused ${paused}`;
    }
  }
  if (command === 'set-config' && args.length === 2) {
    const [key, val] = [String(args[0]), String(args[1])];
    if (key === 'MODE' && (val === 'whitelist' || val === 'blacklist')) {
      return `${CONTROL} set-config MODE ${val}`;
    }
    if (key === 'DELAY_MS' && /^[1-9]\d{2,4}$/.test(val)) {
      const ms = Number(val);
      if (Number.isInteger(ms) && ms >= 100 && ms <= 30000) {
        return `${CONTROL} set-config DELAY_MS ${ms}`;
      }
    }
    if (
      ['SKIP_ACTIVE_AUDIO', 'ALLOW_SYSTEM_APPS', 'PURGE_ON_UNINSTALL'].includes(key) &&
      (val === 'true' || val === 'false')
    ) {
      return `${CONTROL} set-config ${key} ${val}`;
    }
    if (key === 'LOG_LEVEL' && ['warn', 'info', 'debug'].includes(val)) {
      return `${CONTROL} set-config LOG_LEVEL ${val}`;
    }
  }
  if (['list-toggle', 'list-add', 'list-remove'].includes(command) && args.length === 2) {
    const [listName, pkg] = [String(args[0]), String(args[1])];
    if (['whitelist', 'blacklist'].includes(listName) && isValidPackageName(pkg)) {
      return `${CONTROL} ${command} ${listName} ${pkg}`;
    }
  }
  throw new Error('无效的操作或参数');
}

export function validateStatus(data) {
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
    !data.blacklist.every(x => typeof x === 'string') ||
    !Array.isArray(data.history) ||
    !data.history.every(item => item && typeof item === 'object' && typeof item.pkg === 'string') ||
    !Array.isArray(data.logs) ||
    !data.logs.every(line => typeof line === 'string')
  ) {
    throw new Error('模块状态格式不正确，请确认模块安装完整');
  }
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

function querySliceViaBridge(slice) {
  const ksuObj = globalThis.ksu;
  if (!ksuObj) return null;
  const payload = JSON.stringify(slice);

  // Lazy probe handles bridges attached after module import without modifying vendored kernelsu.mjs.
  if (typeof ksuObj.pm === 'function') {
    const pmApi = ksuObj.pm();
    if (pmApi && typeof pmApi.getPackagesInfo === 'function') {
      const raw = pmApi.getPackagesInfo(payload);
      return typeof raw === 'string' ? JSON.parse(raw) : raw;
    }
  }
  if (typeof ksuObj.getPackagesInfo === 'function') {
    const raw = ksuObj.getPackagesInfo(payload);
    return typeof raw === 'string' ? JSON.parse(raw) : raw;
  }
  return pm.support ? pm.getPackagesInfo(slice) : getPackagesInfo(slice);
}

export function getAppIconUrl(pkg) {
  if (typeof pkg !== 'string' || !pkg) return '';
  if (pkg !== 'android' && !isValidPackageName(pkg)) return '';
  return `ksu://icon/${encodeURIComponent(pkg)}`;
}

function normalizePackageMeta(info) {
  if (!info || !info.packageName || info.error) return null;
  const label = typeof info.appLabel === 'string' ? info.appLabel.trim() : '';
  const versionName = typeof info.versionName === 'string' ? info.versionName.trim() : '';
  const rawVc = info.versionCode;
  const parsedVc = rawVc === undefined || rawVc === null || rawVc === '' ? NaN : Number(rawVc);
  const versionCode = Number.isFinite(parsedVc) && parsedVc >= 0 ? parsedVc : null;
  const rawUid = info.uid;
  const parsedUid = rawUid === undefined || rawUid === null || rawUid === '' ? NaN : Number(rawUid);
  const uid = Number.isInteger(parsedUid) && parsedUid >= 0 ? parsedUid : null;
  const isSystem = typeof info.isSystem === 'boolean' ? info.isSystem : null;
  if (!label && !versionName && uid === null && isSystem === null) return null;
  return { label, versionName, versionCode, uid, isSystem };
}

function extractMetaFromSlice(slice, map) {
  if (slice.length === 0) return;
  try {
    const infos = querySliceViaBridge(slice);
    if (Array.isArray(infos)) {
      for (const info of infos) {
        const meta = normalizePackageMeta(info);
        if (meta) map.set(String(info.packageName), meta);
      }
    }
  } catch {
    if (slice.length === 1) return;
    // Binary-split failing batches so one uninstalled manual package does not drop 39 valid entries.
    const mid = Math.floor(slice.length / 2);
    extractMetaFromSlice(slice.slice(0, mid), map);
    extractMetaFromSlice(slice.slice(mid), map);
  }
}

export async function enrichAppMeta(pkgList, options = {}) {
  const map = new Map();
  if (!Array.isArray(pkgList) || pkgList.length === 0) return map;
  if (typeof globalThis.ksu === 'undefined') return map;

  const existing = options.existingMeta instanceof Map
    ? options.existingMeta
    : options.existingLabels instanceof Map
      ? options.existingLabels
      : null;
  const pending = existing
    ? pkgList.filter(pkg => typeof pkg === 'string' && pkg && !existing.has(pkg))
    : pkgList.filter(pkg => typeof pkg === 'string' && pkg);
  if (pending.length === 0) return map;

  const batchSize = Number.isInteger(options.batchSize) && options.batchSize > 0 ? options.batchSize : 40;
  const yieldTick = options.yieldFn || (() => new Promise(resolve => setTimeout(resolve, 0)));
  const signal = options.signal;
  const onBatch = typeof options.onBatch === 'function' ? options.onBatch : null;

  for (let i = 0; i < pending.length; i += batchSize) {
    if (signal?.aborted) break;
    const slice = pending.slice(i, i + batchSize);
    const batchMap = new Map();
    extractMetaFromSlice(slice, batchMap);
    for (const [pkg, meta] of batchMap.entries()) {
      map.set(pkg, meta);
    }
    if (onBatch && batchMap.size > 0 && !signal?.aborted) {
      onBatch(batchMap);
    }
    if (i + batchSize < pending.length && !signal?.aborted) {
      await yieldTick();
    }
  }
  return map;
}

export async function enrichAppLabels(pkgList, options = {}) {
  const labels = new Map();
  const onBatchLabel = typeof options.onBatch === 'function' ? options.onBatch : null;
  const metaMap = await enrichAppMeta(pkgList, {
    ...options,
    onBatch: onBatchLabel
      ? batchMeta => {
          const labelBatch = new Map();
          for (const [pkg, meta] of batchMeta.entries()) {
            if (meta.label) labelBatch.set(pkg, meta.label);
          }
          if (labelBatch.size > 0) onBatchLabel(labelBatch);
        }
      : undefined,
  });
  for (const [pkg, meta] of metaMap.entries()) {
    if (meta.label) labels.set(pkg, meta.label);
  }
  return labels;
}

export function createApiClient(
  executor,
  hasBridge = () => Boolean(globalThis.ksu && typeof globalThis.ksu.exec === 'function'),
  options = {},
) {
  const timeoutMs =
    Number.isFinite(options.timeoutMs) && options.timeoutMs > 0 ? options.timeoutMs : 16000;
  let queueTail = Promise.resolve();

  function parseAndValidate(command, result) {
    if (!result || typeof result !== 'object') {
      throw new Error('模块桥接未返回有效结果');
    }
    const errno = Number(result.errno ?? -1);
    const stdout = typeof result.stdout === 'string' ? result.stdout : '';
    const stderr = typeof result.stderr === 'string' ? result.stderr.trim() : '';

    let data;
    try {
      data = JSON.parse(stdout);
    } catch {
      const detail = stderr ? `：${stderr.slice(0, 160)}` : '';
      throw new Error(`无法解析模块响应（退出码 ${errno}${detail}）`);
    }
    if (errno !== 0 || data.ok === false) {
      throw new Error(data.error || data.message || stderr || `执行失败（退出码 ${errno}）`);
    }
    if (command === 'status') return validateStatus(data);
    if (command === 'apps') return validateApps(data);
    if (data.ok !== true) throw new Error('模块未确认操作成功');
    return data;
  }

  return function call(command, ...args) {
    if (!hasBridge()) {
      return Promise.reject(new Error('请从 KernelSU / KSU Next / APatch / MMRL 模块 WebUI 打开此页面'));
    }
    let shellCommand;
    try {
      shellCommand = buildCommand(command, args);
    } catch (err) {
      return Promise.reject(err);
    }

    let timedOut = false;
    let started = false;
    let timer;

    // Wait for prior in-flight shell command to settle before spawning the next one, avoiding .ctl.lock races.
    const execPromise = queueTail.then(() => {
      if (timedOut) return null;
      return Promise.resolve().then(() => {
        started = true;
        return executor(shellCommand);
      });
    });
    queueTail = execPromise.catch(() => {});

    const timeoutPromise = new Promise((_, reject) => {
      timer = setTimeout(() => {
        timedOut = true;
        const message = started
          ? 'Root 指令响应超时，后台执行尚未确认结束；请稍候后重新打开 WebUI 同步状态'
          : 'Root 指令等待超时，前一条后台指令尚未确认结束，本次操作未执行；请稍候后重新打开 WebUI 同步状态';
        reject(new Error(message));
      }, timeoutMs);
    });

    return Promise.race([execPromise, timeoutPromise]).then(
      result => {
        clearTimeout(timer);
        return parseAndValidate(command, result);
      },
      err => {
        clearTimeout(timer);
        throw err;
      },
    );
  };
}

export const call = createApiClient(exec);
