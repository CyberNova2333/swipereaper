#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
// Test-only tooling. Supply an installed Playwright module; nothing is bundled.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import http from 'node:http';
import { pathToFileURL } from 'node:url';
import { once } from 'node:events';
function arg(name) { const i = process.argv.indexOf(name); return i < 0 ? undefined : process.argv[i + 1]; }
const directory = arg('--directory');
const reportDir = path.resolve(arg('--report') || 'demo-browser-report');
const expectedSource = arg('--source-sha');
const modulePath = process.env.PLAYWRIGHT_MODULE;
if (!modulePath || !/^[0-9a-f]{40}$/.test(expectedSource ?? '')) throw new Error('PLAYWRIGHT_MODULE and --source-sha are required');
const { chromium } = await import(pathToFileURL(path.resolve(modulePath)).href);
const report = { sourceCommit: expectedSource, startedAt: new Date().toISOString(), cases: [], ok: false };
await fs.mkdir(reportDir, { recursive: true });
let server, browser;
try {
  let baseUrl = arg('--url');
  if (directory) {
    const root = await fs.realpath(directory);
    server = http.createServer(async (request, response) => {
      try {
        const url = new URL(request.url, 'http://127.0.0.1');
        assert(url.pathname.startsWith('/swipereaper/'));
        const name = decodeURIComponent(url.pathname.slice('/swipereaper/'.length)) || 'index.html';
        const file = path.resolve(root, name);
        assert(file.startsWith(root + path.sep));
        const bytes = await fs.readFile(file);
        const types = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.mjs': 'text/javascript; charset=utf-8',
          '.css': 'text/css; charset=utf-8', '.json': 'application/json; charset=utf-8' };
        response.writeHead(200, { 'Content-Type': types[path.extname(file)] || 'text/plain; charset=utf-8',
          'Cache-Control': 'no-store' });
        response.end(bytes);
      } catch { response.writeHead(404); response.end('Not found'); }
    });
    server.listen(0, '127.0.0.1'); await once(server, 'listening');
    baseUrl = 'http://127.0.0.1:' + server.address().port + '/swipereaper/';
  }
  const base = new URL(baseUrl);
  assert(directory || base.protocol === 'https:');
  report.url = base.href;
  browser = await chromium.launch({
    ...(process.env.BROWSER_EXECUTABLE ? { executablePath: process.env.BROWSER_EXECUTABLE } : {}),
    headless: true,
  });
  report.browserVersion = browser.version();
  for (const scenario of [
    { name: 'desktop', viewport: { width: 1440, height: 1000 }, hasTouch: false },
    { name: 'touch-storage-denied', viewport: { width: 390, height: 844 }, hasTouch: true },
    { name: 'no-javascript', viewport: { width: 390, height: 844 }, hasTouch: true, javaScriptEnabled: false },
  ]) {
    const entry = { name: scenario.name, viewport: scenario.viewport, steps: [], errors: [], failedRequests: [], externalRequests: [], ok: false };
    report.cases.push(entry);
    const context = await browser.newContext({ ...scenario, locale: 'zh-CN' });
    const page = await context.newPage();
    page.on('pageerror', error => entry.errors.push(error.message));
    page.on('console', message => { if (message.type() === 'error') entry.errors.push(message.text()); });
    page.on('requestfailed', request => entry.failedRequests.push({ url: request.url(), error: request.failure()?.errorText }));
    await context.route('**/*', route => {
      if (new URL(route.request().url()).origin !== base.origin) {
        entry.externalRequests.push(route.request().url()); return route.abort('blockedbyclient');
      }
      return route.continue();
    });
    await context.addInitScript(() => {
      window.__demoForbiddenCalls = [];
      const deny = name => { window.__demoForbiddenCalls.push(name); throw new Error('Forbidden demo capability: ' + name); };
      for (const name of ['ksu', 'KernelSU', 'APatch', 'localStorage', 'sessionStorage']) {
        Object.defineProperty(window, name, { configurable: true, get: () => deny(name) });
      }
      for (const name of ['fetch', 'XMLHttpRequest', 'WebSocket', 'EventSource', 'showOpenFilePicker', 'showSaveFilePicker']) {
        window[name] = () => deny(name);
      }
      Object.defineProperty(navigator, 'clipboard', { configurable: true, get: () => deny('clipboard') });
      navigator.sendBeacon = () => deny('sendBeacon');
    });
    const action = async selector => {
      const target = page.locator(selector);
      if (scenario.hasTouch) await target.tap(); else await target.click();
    };
    const text = async selector => (await page.locator(selector).textContent()).trim();
    const waitText = (selector, value) => page.waitForFunction(
      ({ selector, value }) => document.querySelector(selector)?.textContent.includes(value), { selector, value });
    try {
      const response = await page.goto(base.href, { waitUntil: 'networkidle', timeout: 30000 });
      assert.equal(response.status(), 200);
      assert.match(await page.locator('#demo-source').getAttribute('href'), new RegExp('/tree/' + expectedSource + '$'));
      if (scenario.javaScriptEnabled === false) {
        assert.match(await text('noscript'), /需要 JavaScript/);
        assert.equal(await page.locator('#demo-log-dialog').isVisible(), false);
        entry.steps.push('noscript disclosure and exact source remain readable');
      } else {
        await waitText('#connection-pill', '样例已就绪');
        await page.locator('#apps-list [role=switch][data-pkg="com.example.notes"]').waitFor();
        assert.equal(await page.locator('#apps-list [role=switch][data-pkg="com.example.notes"]').getAttribute('aria-checked'), 'true');
        await page.locator('#app-search').fill('星笺');
        await page.waitForFunction(() => document.querySelectorAll('#apps-list article[data-pkg]').length === 1);
        await action('#apps-list [role=switch][data-pkg="com.example.notes"]');
        assert.equal(await text('#list-count'), '2', 'draft must not immediately change confirmed count');
        await action('#apply-lists');
        await waitText('#list-count', '1');
        assert.equal(await page.locator('#apply-lists').isDisabled(), true);
        entry.steps.push('real input searches original samples and applies a list draft');
        await action('#app-search-clear');
        await action('#toggle-show-system');
        const protectedSwitch = page.locator('#apps-list [role=switch][data-pkg="com.android.systemui"]');
        await protectedSwitch.waitFor();
        assert.equal(await protectedSwitch.getAttribute('data-locked-reason'), 'protected');
        entry.steps.push('protected sample app remains locked');
        await action('#tab-policy');
        await page.locator('#delay-input').fill('1200');
        await action('#apply-config');
        await waitText('#config-action-message', '配置已保存');
        assert.equal(await page.locator('#apply-config').isDisabled(), true);
        await action('#tab-apps');
        await waitText('#daemon-message', '1200ms');
        await action('#btn-pause');
        await waitText('#daemon-status', '已暂停');
        await action('#btn-pause');
        await waitText('#daemon-status', '运行中');
        entry.steps.push('real input applies delay and toggles sample pause/resume');
        await action('#tab-logs');
        await waitText('#logs', '样例');
        await action('#copy-logs');
        assert.equal(await page.locator('#demo-log-dialog').isVisible(), true);
        assert.match(await page.locator('#demo-log-text').inputValue(), /样例/);
        await action('#demo-close-logs');
        await action('#clear-logs');
        await action('#clear-logs');
        await waitText('#history-count', '0');
        entry.steps.push('sample logs open in-page and explicit confirmation clears page memory');
        if (scenario.hasTouch) {
          await page.setViewportSize({ width: 844, height: 390 });
          await action('#tab-policy');
          assert.equal(await page.locator('#delay-input').inputValue(), '1200');
          assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
          await page.screenshot({ path: path.join(reportDir, scenario.name + '-landscape.png'), fullPage: true });
          entry.steps.push('landscape keeps applied policy and has no horizontal overflow');
          await page.setViewportSize(scenario.viewport);
        }
        entry.forbiddenCallsBeforeReset = await page.evaluate(() => window.__demoForbiddenCalls);
        assert.deepEqual(entry.forbiddenCallsBeforeReset, []);
        await action('#demo-reset');
        await waitText('#connection-pill', '样例已就绪');
        assert.equal(await text('#list-count'), '2');
        await action('#tab-policy');
        assert.equal(await page.locator('#delay-input').inputValue(), '800');
        entry.forbiddenCallsAfterReset = await page.evaluate(() => window.__demoForbiddenCalls);
        assert.deepEqual(entry.forbiddenCallsAfterReset, []);
        entry.steps.push('reset reload restores all sample data without storage, root bridge, network or clipboard access');
      }
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
      assert.deepEqual(entry.errors, []);
      assert.deepEqual(entry.failedRequests, []);
      assert.deepEqual(entry.externalRequests, []);
      await page.screenshot({ path: path.join(reportDir, scenario.name + '.png'), fullPage: true });
      entry.ok = true;
    } catch (error) {
      entry.failure = error.stack ?? String(error);
      await page.screenshot({ path: path.join(reportDir, scenario.name + '-failure.png'), fullPage: true }).catch(() => {});
    } finally { await context.close(); }
  }
  report.ok = report.cases.every(entry => entry.ok);
} catch (error) { report.failure = error.stack ?? String(error); }
finally {
  await browser?.close();
  if (server) await new Promise(resolve => server.close(resolve));
  report.finishedAt = new Date().toISOString();
  await fs.writeFile(path.join(reportDir, 'report.json'), JSON.stringify(report, null, 2) + '\n');
}
console.log(JSON.stringify(report, null, 2));
if (!report.ok) process.exitCode = 1;
