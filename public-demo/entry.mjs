// SPDX-License-Identifier: AGPL-3.0-only
// The static demo assembles the shared UI with in-memory capabilities only.
import { mountApp } from '../module/webroot/app.mjs';
import { createDemoClient } from './client.mjs';
import { BUILD_INFO } from './build-info.mjs';

function bootstrap() {
  const demo = createDemoClient();
  const description = document.getElementById('demo-description');
  description.textContent = '所有设备、应用和记录均为原创样例。操作仅改变本页状态，刷新后还原；不会连接设备、执行强停或发送数据。';
  const source = document.getElementById('demo-source');
  source.href = BUILD_INFO.correspondingSource;
  source.textContent = '源码 ' + BUILD_INFO.sourceCommit.slice(0, 12);
  document.getElementById('demo-build-state').textContent =
    BUILD_INFO.sourceDirty ? '本地审阅构建 · 尚未发布' : '公开演示 · 固定源码构建';
  document.getElementById('demo-reset').addEventListener('click', () => window.location.reload());

  const textDialog = document.getElementById('demo-log-dialog');
  document.getElementById('demo-close-logs').addEventListener('click', () => textDialog.close());
  const controls = mountApp(document, demo.call, {
    autoPollMs: 0,
    nowSec: demo.nowSec,
    appMetadata: demo.appMetadata,
    preferenceStorage: demo.preferenceStorage,
    presentMessage: value => '演示 · ' + String(value).replaceAll('设备', '样例'),
    describeStatus: ({ daemon, config }) => ({
      connection: '样例已就绪',
      title: daemon.paused ? '演示：监听已暂停' : '演示：监听运行中',
      message: '样例策略：延迟 ' + config.delayMs + 'ms。此页面不执行任何设备操作。',
      pauseAction: daemon.paused ? '演示恢复' : '演示暂停',
    }),
    showLogsText: async (_doc, text) => {
      const area = document.getElementById('demo-log-text');
      area.value = text;
      textDialog.showModal();
      area.focus();
      return '样例日志已在页面内展示';
    },
  });
  window.addEventListener('pagehide', event => { if (!event.persisted) controls.destroy(); });
  document.documentElement.dataset.demoReady = 'true';
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', bootstrap, { once: true });
} else {
  bootstrap();
}
