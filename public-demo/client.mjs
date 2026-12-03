// SPDX-License-Identifier: AGPL-3.0-only
// Original sample data for this page only. No shell, device, storage or network adapter.
import {
  getConfigRevision, validateConfig, validateLists, validateListsSnapshot,
  validateStatusLite, validateActivity, validateApps, isCoreProtectedPackage,
} from '../module/webroot/contract.mjs';

export const SAMPLE_TIME = Date.UTC(2026, 11, 3, 8, 0, 0) / 1000;
const DEFAULT_CONFIG = Object.freeze({
  mode: 'whitelist', delayMs: 800, skipActiveAudio: true,
  allowSystemApps: false, purgeOnUninstall: false, logLevel: 'info',
});
const APPS = Object.freeze([
  ['com.example.notes', '星笺笔记', true],
  ['com.example.music', '林间音乐', true],
  ['com.example.puzzle', '方块拼图', true],
  ['com.example.reader', '纸页阅读', true],
  ['com.example.recorder', '微光录音', true],
  ['com.example.tools', '简洁工具', true],
  ['com.example.launcher', '样例桌面', false],
  ['com.example.keyboard', '样例输入法', false],
  ['com.android.systemui', '系统界面（样例）', false],
]);
const clone = value => structuredClone(value);

function makeState() {
  return {
    ok: true,
    daemon: {
      running: true, pid: 0, paused: false, disabled: false, framework: '原创设备样例',
      startedAt: SAMPLE_TIME - 3600, stopCount: 2, skippedCount: 3, taskCount: 4,
      lastEventAt: SAMPLE_TIME - 10, activeFg: 'com.example.notes',
      lastStoppedPkg: 'com.example.puzzle', lastError: '',
      protectedLauncher: 'com.example.launcher', protectedImes: ['com.example.keyboard'],
    },
    config: { ...DEFAULT_CONFIG },
    whitelist: ['com.example.music', 'com.example.notes'],
    blacklist: [],
    history: [
      { ts: SAMPLE_TIME - 10, time: '样例 16:00', pkg: 'com.example.music',
        reason: '样例事件', outcome: 'skipped', detail: '演示：音频保护；未读取设备音频' },
      { ts: SAMPLE_TIME - 30, time: '样例 15:59', pkg: 'com.example.puzzle',
        reason: '样例划卡', outcome: 'stopped', detail: '演示结果；没有执行系统强停' },
      { ts: SAMPLE_TIME - 70, time: '样例 15:58', pkg: 'com.example.notes',
        reason: '样例切回前台', outcome: 'skipped', detail: '演示：已取消待处理事件' },
    ],
    logs: [
      '[样例 16:00:00] [INFO] 载入原创演示数据；未连接设备',
      '[样例 15:59:50] [INFO] com.example.music 音频保护场景（示例）',
      '[样例 15:59:30] [WARN] com.example.puzzle 处置记录仅用于展示',
    ],
  };
}

export function createDemoClient() {
  let state = makeState();
  let clock = SAMPLE_TIME;
  let tail = Promise.resolve();
  const preferences = new Map();

  const status = () => validateStatusLite({
    ok: true, daemon: clone(state.daemon), config: clone(state.config),
    configRevision: getConfigRevision(state.config),
    whitelist: [...state.whitelist], blacklist: [...state.blacklist],
  });
  const lists = () => validateListsSnapshot({
    mode: state.config.mode, allowSystemApps: state.config.allowSystemApps,
    whitelist: [...state.whitelist], blacklist: [...state.blacklist],
  });
  const log = text => {
    clock += 1;
    state.logs.unshift('[本页演示] [INFO] ' + text);
    state.logs = state.logs.slice(0, 50);
  };
  function noArguments(args) {
    if (args.length) throw new Error('演示操作不接受额外参数');
  }
  function conflict(message, code, snapshot) {
    const error = new Error(message);
    Object.assign(error, snapshot, { code });
    return error;
  }

  function execute(command, args) {
    if (typeof command !== 'string') throw new Error('演示操作名称无效');
    if (command === 'status-lite') { noArguments(args); return status(); }
    if (command === 'activity') {
      noArguments(args);
      return validateActivity({ ok: true, history: clone(state.history), logs: [...state.logs] });
    }
    if (command === 'apps') {
      noArguments(args);
      return validateApps({ ok: true, apps: APPS.map(([pkg, , thirdParty]) => ({
        pkg, thirdParty, whitelisted: state.whitelist.includes(pkg), blacklisted: state.blacklist.includes(pkg),
      })) });
    }
    if (command === 'apply-config') {
      if (args.length !== 2) throw new Error('演示策略参数无效');
      const desired = validateConfig(args[1]);
      if (args[0] !== getConfigRevision(state.config)) {
        throw conflict('本页样例策略已改变，请刷新策略后重试', 'CONFIG_CONFLICT', status());
      }
      const changed = getConfigRevision(desired) !== getConfigRevision(state.config);
      state.config = clone(desired);
      log('样例策略已保存在本页内存中');
      return { ok: true, changed, config: clone(state.config), configRevision: getConfigRevision(state.config) };
    }
    if (command === 'apply-lists') {
      if (args.length !== 2) throw new Error('演示名单参数无效');
      const baseline = validateListsSnapshot(args[0]);
      const desired = validateLists(args[1]);
      if (JSON.stringify(baseline) !== JSON.stringify(lists())) {
        throw conflict('本页样例名单已改变，请刷新名单后重试', 'LISTS_CONFLICT', lists());
      }
      const protectedNames = new Set([state.daemon.protectedLauncher, ...state.daemon.protectedImes]);
      if ([...desired.whitelist, ...desired.blacklist].some(pkg => isCoreProtectedPackage(pkg) || protectedNames.has(pkg))) {
        throw new Error('演示保留核心、桌面与输入法保护，不能加入这些样例包');
      }
      const changed = JSON.stringify([desired.whitelist, desired.blacklist]) !== JSON.stringify([state.whitelist, state.blacklist]);
      state.whitelist = [...desired.whitelist];
      state.blacklist = [...desired.blacklist];
      log('样例名单已保存在本页内存中');
      return { ok: true, changed, ...lists() };
    }
    if (command === 'set-paused') {
      if (args.length !== 1 || !['true', 'false'].includes(args[0])) throw new Error('演示暂停参数无效');
      state.daemon.paused = args[0] === 'true';
      log(state.daemon.paused ? '暂停样例监听状态' : '恢复样例监听状态');
      return { ok: true, message: '只更新了本页样例监听状态' };
    }
    if (command === 'start-daemon' || command === 'restart-daemon') {
      noArguments(args);
      state.daemon.running = true;
      state.daemon.paused = false;
      state.daemon.startedAt = clock;
      log('重置样例运行状态；没有启动进程');
      return { ok: true };
    }
    if (command === 'clear-logs') {
      noArguments(args);
      state.logs = [];
      state.history = [];
      return { ok: true };
    }
    throw new Error('公开演示不支持此操作');
  }

  return Object.freeze({
    call(command, ...args) {
      const result = tail.then(() => clone(execute(command, args)));
      tail = result.catch(() => {});
      return result;
    },
    nowSec: () => clock,
    preferenceStorage: () => ({
      getItem: key => preferences.get(String(key)) ?? null,
      setItem: (key, value) => { preferences.set(String(key), String(value)); },
    }),
    async appMetadata(packages, options = {}) {
      const found = new Map();
      if (options.signal?.aborted) return found;
      for (let i = 0; i < APPS.length; i += 1) {
        const [pkg, label, thirdParty] = APPS[i];
        if (packages.includes(pkg)) found.set(pkg, {
          label, versionName: '样例 1.0', versionCode: 1,
          uid: thirdParty ? 11000 + i : 1000 + i, isSystem: !thirdParty,
        });
      }
      if (!options.signal?.aborted && found.size) options.onBatch?.(found);
      return found;
    },
  });
}
