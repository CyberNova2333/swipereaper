// SPDX-License-Identifier: AGPL-3.0-only
// Android module entry. The public demo never includes this file or api.mjs.
import { mountApp } from './app.mjs';
import { call, enrichAppMeta, getAppIconUrl } from './api.mjs';

async function copyText(doc, text) {
  if (typeof navigator !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
    await navigator.clipboard.writeText(text);
    return;
  }
  const area = doc.createElement('textarea');
  area.value = text;
  area.setAttribute('readonly', '');
  area.style.position = 'fixed';
  area.style.opacity = '0';
  doc.body.appendChild(area);
  area.select();
  const ok = typeof doc.execCommand === 'function' ? doc.execCommand('copy') : false;
  doc.body.removeChild(area);
  if (!ok) throw new Error('剪贴板写入失败');
}

export function mountNativeApp(doc, apiCall = call, options = {}) {
  return mountApp(doc, apiCall, {
    appMetadata: enrichAppMeta,
    appIconUrl: pkg => typeof globalThis.ksu !== 'undefined' ? getAppIconUrl(pkg) : '',
    preferenceStorage: () => typeof window !== 'undefined' ? window.localStorage : null,
    showLogsText: copyText,
    ...options,
  });
}

if (typeof document !== 'undefined' && document.getElementById('panel-apps')) {
  const bootstrap = () => mountNativeApp(document);
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', bootstrap, { once: true });
  } else {
    bootstrap();
  }
}
