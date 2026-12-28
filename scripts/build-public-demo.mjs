#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { REPOSITORY, SITE_URL, COPY_FILES, PUBLIC_FILES, INPUT_FILES, CSP } from './public-demo-files.mjs';
import { verifyDirectory } from './verify-public-demo.mjs';

const DEFAULT_ROOT = fileURLToPath(new URL('../', import.meta.url));
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const jsonBytes = value => Buffer.from(JSON.stringify(value, null, 2) + '\n');
function replaceOnce(text, before, after) {
  if (text.split(before).length !== 2) throw new Error('Expected one HTML marker: ' + before);
  return text.replace(before, after);
}
function labelButton(html, id, label) {
  const re = new RegExp('(<button\\b[^>]*\\bid="' + id + '"[^>]*>)([\\s\\S]*?)(</button>)', 'g');
  let count = 0;
  const result = html.replace(re, (_all, start, _body, end) => { count += 1; return start + label + end; });
  if (count !== 1) throw new Error('Expected one button: ' + id);
  return result;
}
function renderHtml(template, info) {
  let html = replaceOnce(template, '<title>SwipeReaper</title>', '<title>SwipeReaper · 公开交互演示</title>');
  html = replaceOnce(html, '<h1 class="top-bar-title">SwipeReaper</h1>', '<h1 class="top-bar-title">SwipeReaper 演示</h1>');
  html = replaceOnce(html, '<body>', '<body data-demo="true">');
  html = replaceOnce(html, '  <link rel="stylesheet" href="/internal/insets.css">\n', '');
  html = replaceOnce(html, '  <link rel="stylesheet" href="/internal/colors.css">\n', '');
  html = replaceOnce(html, 'href="style.css"', 'href="module/webroot/style.css"');
  html = replaceOnce(html, '<script type="module" src="native-entry.mjs"></script>',
    '<link rel="stylesheet" href="public-demo/demo.css">\n  <script type="module" src="public-demo/entry.mjs"></script>');
  const csp = /(<meta http-equiv="Content-Security-Policy" content=")[^"]*(">)/g;
  if ([...html.matchAll(csp)].length !== 1) throw new Error('CSP marker missing');
  html = html.replace(csp, (_all, a, b) => a + CSP + b);
  const intro = [
    '<section class="demo-intro" aria-labelledby="demo-title">',
    '  <div class="demo-eyebrow"><span>PUBLIC DEMO</span><span id="demo-build-state">' + (info.sourceDirty ? '本地审阅构建 · 尚未发布' : '公开演示 · 固定源码构建') + '</span></div>',
    '  <h2 id="demo-title">先体验界面，再了解划卡策略</h2>',
    '  <p id="demo-description">所有设备、应用和记录均为原创样例。操作仅改变本页状态，刷新后还原；不会连接设备、执行强停或发送数据。</p>',
    '  <p class="demo-english" lang="en">Interactive UI with original sample data. Changes stay in this page and reset on reload. No device connection, system commands, or live telemetry.</p>',
    '  <div class="demo-actions"><button class="demo-reset" id="demo-reset" type="button">重置本页演示</button>',
    '    <a id="demo-source" href="' + info.correspondingSource + '" target="_blank" rel="noopener noreferrer">源码 ' + info.sourceCommit.slice(0, 12) + '</a>',
    '    <a href="' + REPOSITORY + '/blob/' + info.sourceCommit + '/README.md" target="_blank" rel="noopener noreferrer">安装与使用说明</a></div>',
    '  <noscript><p class="demo-noscript">此交互演示需要 JavaScript。以下界面是静态样例，按钮不会执行操作；可直接查看项目源码与许可。</p></noscript>',
    '</section>',
  ].join('\n');
  html = replaceOnce(html, '    <main class="content">', '    <main class="content">\n' + intro);
  html = html.replace('正在读取设备', '准备样例数据').replace('正在通过 Root WebUI 接口获取运行状态…', '正在载入本页原创样例…');
  html = html.replace('累计强停', '样例强停').replace('保护跳过', '样例保护');
  html = html.replace('修改先暂存于本页，点击“应用更改”后保存，无需重启设备。',
    '修改先暂存于本页，点击“应用更改”后写入本页样例；刷新页面即还原。');
  for (const [id, label] of [
    ['btn-start', '演示启动'], ['btn-pause', '演示暂停'], ['btn-restart-daemon', '演示重置运行状态'],
    ['btn-reset-config', '载入样例默认策略'], ['copy-logs', '查看样例文本'], ['clear-logs', '清空本页样例'],
  ]) html = labelButton(html, id, label);
  const footer = [
    '<footer class="demo-footer">',
    '  <nav aria-label="来源与许可"><a href="LICENSE">GNU AGPLv3 完整文本</a>',
    '  <a href="LICENSE-ADDITIONAL_TERMS-zh-CN.md">项目附加条款</a>',
    '  <a href="LICENSE-ADDITIONAL_TERMS-en.md" lang="en">Additional terms</a>',
    '  <a href="ASSETS_LICENSES.md">作者与资产许可清单</a><a href="demo-info.json">构建回执</a></nav>',
    '  <p>CyberNova · SwipeReaper。原生模块与本页共用界面和校验逻辑；本演示不包含 Root 桥接库、控制脚本或守护进程。样例记录不能代替真机验收。</p>',
    '</footer>',
  ].join('\n');
  html = replaceOnce(html, '    </main>', footer + '\n    </main>');
  html = replaceOnce(html, '</body>', [
    '<dialog id="demo-log-dialog" class="demo-log-dialog" aria-labelledby="demo-log-title">',
    '  <h2 id="demo-log-title">本页样例日志</h2><p>只在页面内展示，不读写系统剪贴板或文件。</p>',
    '  <textarea id="demo-log-text" readonly aria-label="样例日志文本"></textarea>',
    '  <button id="demo-close-logs" class="demo-reset" type="button">关闭</button>',
    '</dialog>', '</body>',
  ].join('\n'));
  return html;
}
async function readInput(root, name) {
  let cursor = root;
  for (const segment of name.split('/')) {
    cursor = path.join(cursor, segment);
    const stat = await fs.lstat(cursor);
    if (stat.isSymbolicLink()) throw new Error('Source symlink is not allowed: ' + name);
  }
  const bytes = await fs.readFile(cursor);
  return bytes;
}
export async function buildPublicDemo({ rootDir = DEFAULT_ROOT, outputDir, expectedSource, allowDirty = false } = {}) {
  const root = await fs.realpath(rootDir);
  if (!outputDir) throw new Error('An explicit output directory is required');
  const output = path.resolve(outputDir);
  if (output === root || root.startsWith(output + path.sep)) throw new Error('Unsafe output directory');
  try { await fs.lstat(output); throw new Error('Output already exists: ' + output); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
  const sourceCommit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
  if (!/^[0-9a-f]{40}$/.test(sourceCommit) || (expectedSource && expectedSource !== sourceCommit)) throw new Error('Source commit mismatch');
  const sourceDirty = Boolean(execFileSync('git', ['--no-optional-locks', 'status', '--porcelain=v1', '--untracked-files=all'], { cwd: root, encoding: 'utf8' }).trim());
  if (sourceDirty && !allowDirty) throw new Error('Public build requires a clean checkout; use --allow-dirty only for local review');
  const sourceFiles = [];
  const inputs = new Map();
  for (const name of INPUT_FILES) {
    const bytes = await readInput(root, name);
    inputs.set(name, bytes);
    sourceFiles.push({ path: name, bytes: bytes.length, sha256: digest(bytes) });
  }
  const revision = digest(jsonBytes(sourceFiles));
  const info = {
    schema: 1, project: 'swipereaper', mode: 'static-demo', sourceRepository: REPOSITORY, publicUrl: SITE_URL,
    sourceCommit, sourceDirty, revision, correspondingSource: REPOSITORY + '/tree/' + sourceCommit,
    sampleData: 'original-fictional-device', stateScope: 'page-memory',
    nativeBridge: false, systemActions: false, outboundRequests: false,
  };
  await fs.mkdir(path.dirname(output), { recursive: true });
  const stage = await fs.mkdtemp(path.join(path.dirname(output), '.swipereaper-demo-'));
  try {
    for (const name of COPY_FILES) {
      const target = path.join(stage, name);
      await fs.mkdir(path.dirname(target), { recursive: true });
      await fs.writeFile(target, inputs.get(name), { flag: 'wx' });
    }
    await fs.writeFile(path.join(stage, 'index.html'), renderHtml(inputs.get('module/webroot/index.html').toString('utf8'), info), { flag: 'wx' });
    await fs.writeFile(path.join(stage, '.nojekyll'), '', { flag: 'wx' });
    await fs.writeFile(path.join(stage, 'CNAME'), new URL(SITE_URL).hostname + '\n', { flag: 'wx' });
    await fs.writeFile(path.join(stage, 'robots.txt'), 'User-agent: ClaudeBot\nDisallow: /\n\nUser-agent: Claude-SearchBot\nDisallow: /\n\nUser-agent: Claude-User\nDisallow: /\n\nUser-agent: Claude-Web\nDisallow: /\n\nUser-agent: anthropic-ai\nDisallow: /\n\nUser-agent: *\nAllow: /\n', { flag: 'wx' });
    await fs.writeFile(path.join(stage, 'demo-info.json'), jsonBytes(info), { flag: 'wx' });
    await fs.writeFile(path.join(stage, 'public-demo/build-info.mjs'), '// Generated from this exact build.\nexport const BUILD_INFO = Object.freeze(' + JSON.stringify(info) + ');\n', { flag: 'wx' });
    const files = [];
    for (const name of PUBLIC_FILES) {
      const bytes = await fs.readFile(path.join(stage, name));
      files.push({ path: name, bytes: bytes.length, sha256: digest(bytes) });
    }
    await fs.writeFile(path.join(stage, 'publication-files.json'), jsonBytes({ schema: 1, sourceCommit, revision, sourceFiles, files }), { flag: 'wx' });
    const result = await verifyDirectory(stage, { expectedSource: sourceCommit, allowDirty, rootDir: root });
    await fs.rename(stage, output);
    return { ...result, outputDir: output };
  } finally {
    await fs.rm(stage, { recursive: true, force: true });
  }
}
function arg(name) { const i = process.argv.indexOf(name); return i < 0 ? undefined : process.argv[i + 1]; }
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  buildPublicDemo({ outputDir: arg('--output'), expectedSource: arg('--source-sha'), allowDirty: process.argv.includes('--allow-dirty') })
    .then(result => console.log(JSON.stringify(result, null, 2)))
    .catch(error => { console.error(error.message); process.exitCode = 1; });
}
