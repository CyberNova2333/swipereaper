import { exec, getPackagesInfo, pm } from './vendor/kernelsu.mjs';
import {
  CONFIG_KEYS, getConfigRevision, isValidPackageName, validateConfig,
  validateConfigSnapshot, validateLists, validateListsSnapshot,
  validateStatusLite, validateActivity, validateStatus, validateApps, yieldToUi,
} from './contract.mjs';
export * from './contract.mjs';

const CONTROL = '/system/bin/sh /data/adb/modules/swipereaper/control.sh';
const VALID_SIMPLE_CMDS = new Set([
  'status',
  'status-lite',
  'activity',
  'apps',
  'toggle-pause',
  'start-daemon',
  'restart-daemon',
  'clear-logs',
  'reset-config',
]);

function validateConfigRevision(revision) {
  if (typeof revision !== 'string') throw new Error('配置版本格式不正确');
  const parts = revision.split(':');
  if (parts.length !== 7 || parts[0] !== 'v1'
      || !/^[1-9]\d{2,4}$/.test(parts[2])
      || !parts.slice(3, 6).every(value => value === 'true' || value === 'false')) {
    throw new Error('配置版本格式不正确');
  }
  const config = {
    mode: parts[1], delayMs: Number(parts[2]), skipActiveAudio: parts[3] === 'true',
    allowSystemApps: parts[4] === 'true', purgeOnUninstall: parts[5] === 'true', logLevel: parts[6],
  };
  if (getConfigRevision(config) !== revision) throw new Error('配置版本格式不正确');
  return revision;
}

// Strict command allowlist: no free-form arguments reach the root shell bridge.
export function buildCommand(command, args = []) {
  if (typeof command !== 'string' || !Array.isArray(args)) {
    throw new Error('无效的操作或参数');
  }
  if (command === 'apply-config' && args.length === 2) {
    const revision = validateConfigRevision(args[0]);
    const config = validateConfig(args[1]);
    // Fixed, strictly typed tokens only: no JSON or free-form shell argument.
    return `${CONTROL} apply-config ${revision} ${CONFIG_KEYS.map(key => String(config[key])).join(' ')}`;
  }
  if (command === 'apply-lists' && args.length === 2) {
    const rawBase = args[0];
    const keys = ['mode', 'allowSystemApps', 'whitelist', 'blacklist'];
    if (!rawBase || typeof rawBase !== 'object' || Array.isArray(rawBase)
        || Object.keys(rawBase).length !== keys.length
        || !keys.every(key => Object.prototype.hasOwnProperty.call(rawBase, key))) {
      throw new Error('名单基线格式不正确');
    }
    const base = validateListsSnapshot(rawBase);
    const desired = validateLists(args[1]);
    // Package validation excludes every shell metacharacter, including quotes.
    // Quoting the canonical CSV also represents the empty list unambiguously.
    const csv = items => `'${items.join(',')}'`;
    return `${CONTROL} apply-lists ${base.mode} ${base.allowSystemApps} ${[base.whitelist, base.blacklist, desired.whitelist, desired.blacklist].map(csv).join(' ')}`;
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

async function extractMetaFromSlice(slice, map, yieldTick, signal) {
  if (slice.length === 0) return;
  // JavascriptInterface metadata calls are synchronous in Android WebViews.
  // Yield before every bridge call, including retries, so paint/input can run.
  await yieldTick();
  if (signal?.aborted) return;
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
    // A missing package must not discard the rest of the batch. Split recovery
    // also yields; an unsupported host must not monopolize a single UI task.
    const mid = Math.floor(slice.length / 2);
    await extractMetaFromSlice(slice.slice(0, mid), map, yieldTick, signal);
    if (!signal?.aborted) await extractMetaFromSlice(slice.slice(mid), map, yieldTick, signal);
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

  const batchSize = Number.isInteger(options.batchSize) && options.batchSize > 0 ? options.batchSize : 12;
  const yieldTick = options.yieldFn || yieldToUi;
  const signal = options.signal;
  const onBatch = typeof options.onBatch === 'function' ? options.onBatch : null;

  for (let i = 0; i < pending.length; i += batchSize) {
    if (signal?.aborted) break;
    const slice = pending.slice(i, i + batchSize);
    const batchMap = new Map();
    await extractMetaFromSlice(slice, batchMap, yieldTick, signal);
    for (const [pkg, meta] of batchMap.entries()) {
      map.set(pkg, meta);
    }
    if (onBatch && batchMap.size > 0 && !signal?.aborted) {
      onBatch(batchMap);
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

let spawnCallbackCounter = 0;

export function createBridgeExecutor(fallback = exec) {
  return command => {
    const bridge = globalThis.ksu;
    if (typeof bridge?.spawn !== 'function') return fallback(command);
    // Some hosts synchronously block in exec(), even though its JS wrapper
    // returns a Promise. Their spawn interface queues the native shell job.
    // Never replay a failed spawn through exec: it could duplicate a write.
    return new Promise((resolve, reject) => {
      const scope = globalThis.window || globalThis;
      let callbackName;
      do { callbackName = `swipereaper_spawn_${Date.now()}_${spawnCallbackCounter++}`; }
      while (Object.prototype.hasOwnProperty.call(scope, callbackName));
      const stdout = [];
      const stderr = [];
      let outputLength = 0;
      let outputError = null;
      let bridgeError = null;
      let exited = false;
      let cleanupTimer;
      const cleanup = () => {
        clearTimeout(cleanupTimer);
        if (scope[callbackName] === callback) delete scope[callbackName];
      };
      const append = (target, event, value) => {
        if (event !== 'data' || exited || outputError) return;
        const line = String(value ?? '');
        outputLength += line.length + 1;
        if (outputLength > 4 * 1024 * 1024) {
          outputError = new Error('模块响应过大，请刷新后重试');
          return;
        }
        target.push(line);
      };
      const callback = {
        stdout: { emit: (event, value) => append(stdout, event, value) },
        stderr: { emit: (event, value) => append(stderr, event, value) },
        emit(event, value) {
          if (event === 'error') {
            if (exited) cleanup();
            else bridgeError = value instanceof Error ? value : new Error(String(value?.message || value || 'Root 进程发生错误'));
            // Error notification alone does not confirm process termination.
            return;
          }
          if (event !== 'exit' || exited) return;
          exited = true;
          const errno = Number.isInteger(Number(value)) ? Number(value) : -1;
          if (errno === 0) cleanup();
          else {
            // BakaSU emits error immediately after a nonzero exit. Keep a
            // short-lived no-op receiver for that event, then remove it even
            // on hosts which send only exit. It cannot release FIFO twice.
            cleanupTimer = setTimeout(cleanup, 1000);
            cleanupTimer?.unref?.();
          }
          if (outputError) reject(outputError);
          else if (bridgeError && errno === 0) reject(bridgeError);
          else resolve({ errno, stdout: stdout.join('\n'), stderr: stderr.join('\n') || bridgeError?.message || '' });
        },
      };
      // Install every receiver before entering native code: callbacks may run
      // synchronously or the bridge may throw before it returns a child.
      scope[callbackName] = callback;
      try { bridge.spawn(command, '[]', '{}', callbackName); }
      catch (error) { cleanup(); reject(error); }
    });
  };
}

export function createApiClient(
  executor,
  hasBridge = () => Boolean(globalThis.ksu && (typeof globalThis.ksu.exec === 'function' || typeof globalThis.ksu.spawn === 'function')),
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
      const error = new Error(data.error || data.message || stderr || `执行失败（退出码 ${errno}）`);
      if (typeof data.code === 'string' && data.code.length <= 64) error.code = data.code;
      // Preserve a conflict snapshot only when its six values and revision agree.
      if (data.config !== undefined || data.configRevision !== undefined) {
        try { Object.assign(error, validateConfigSnapshot(data)); } catch { /* Keep the original error. */ }
      }
      if (data.whitelist !== undefined || data.blacklist !== undefined) {
        try { Object.assign(error, validateListsSnapshot(data)); } catch { /* Keep the original error. */ }
      }
      throw error;
    }
    if (command === 'status') return validateStatus(data);
    if (command === 'status-lite') return validateStatusLite(data);
    if (command === 'activity') return validateActivity(data);
    if (command === 'apps') return validateApps(data);
    if (command === 'apply-config') {
      if (data.ok !== true || typeof data.changed !== 'boolean') throw new Error('模块未确认配置保存成功');
      return { ...data, ...validateConfigSnapshot(data) };
    }
    if (command === 'apply-lists') {
      if (data.ok !== true || typeof data.changed !== 'boolean') throw new Error('模块未确认名单保存成功');
      return { ...data, ...validateListsSnapshot(data) };
    }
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
          ? 'Root 指令响应超时，后台执行尚未确认结束；请稍候，本页未应用的配置会保留'
          : 'Root 指令等待超时，前一条后台指令尚未确认结束，本次操作未执行；请稍候，本页未应用的配置会保留';
        const error = new Error(message);
        error.code = started ? 'COMMAND_TIMEOUT' : 'QUEUE_TIMEOUT';
        error.mayHaveRun = started;
        reject(error);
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

export const call = createApiClient(createBridgeExecutor());
