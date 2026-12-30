#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
import fs from 'node:fs/promises';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { REPOSITORY, SITE_URL, COPY_FILES, PUBLIC_FILES, INPUT_FILES, CSP, ROBOTS_TXT } from './public-demo-files.mjs';
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const jsonBytes = value => Buffer.from(JSON.stringify(value, null, 2) + '\n');
function ensure(ok, message) { if (!ok) throw new Error(message); }
function samePaths(items, expected, label) {
  ensure(Array.isArray(items), label + ' must be an array');
  ensure(JSON.stringify(items.map(x => x.path)) === JSON.stringify(expected), label + ' allowlist/order mismatch');
  for (const item of items) ensure(Number.isSafeInteger(item.bytes) && item.bytes >= 0 && /^[0-9a-f]{64}$/.test(item.sha256), label + ' invalid digest entry');
}
function checkReceipt(info, manifest, expectedSource, allowDirty) {
  ensure(info.schema === 1 && info.project === 'swipereaper' && info.mode === 'static-demo', 'Invalid demo receipt');
  ensure(/^[0-9a-f]{40}$/.test(info.sourceCommit) && (!expectedSource || info.sourceCommit === expectedSource), 'Source commit mismatch');
  ensure(typeof info.sourceDirty === 'boolean' && (allowDirty || !info.sourceDirty), 'Dirty build cannot be published');
  ensure(info.sourceRepository === REPOSITORY && info.correspondingSource === REPOSITORY + '/tree/' + info.sourceCommit, 'Invalid corresponding source');
  ensure(info.publicUrl === SITE_URL, 'Invalid canonical demo URL in receipt');
  ensure(info.sampleData === 'original-fictional-device' && info.stateScope === 'page-memory', 'Invalid sample boundary');
  ensure(info.nativeBridge === false && info.systemActions === false && info.outboundRequests === false, 'Unsafe demo capabilities');
  ensure(manifest.schema === 1 && manifest.sourceCommit === info.sourceCommit && manifest.revision === info.revision, 'Manifest identity mismatch');
  samePaths(manifest.sourceFiles, INPUT_FILES, 'Source files');
  samePaths(manifest.files, PUBLIC_FILES, 'Public files');
  ensure(sha(jsonBytes(manifest.sourceFiles)) === info.revision, 'Source fingerprint mismatch');
}
function checkContent(files, info) {
  ensure(files.get('CNAME').toString('utf8') === new URL(SITE_URL).hostname + '\n', 'Unexpected CNAME hostname');
  ensure(files.get('robots.txt').toString('utf8') === ROBOTS_TXT, 'Unexpected robots.txt content');
  const html = files.get('index.html').toString('utf8');
  ensure(html.includes('content="' + CSP + '"'), 'Strict demo CSP missing');
  ensure(html.includes('data-demo="true"') && html.includes('id="demo-description"') && html.includes('<noscript>'), 'Visible sample disclosure missing');
  ensure(html.includes(info.correspondingSource), 'Exact source link missing');
  ensure(!html.includes('/internal/') && !html.includes('native-entry.mjs') && !html.includes('ksu:'), 'Native HTML reference leaked');
  const scripts = [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)];
  ensure(
    scripts.length === 2
      && scripts[0][1].includes('src="public-demo/anti-claude.js"')
      && scripts[0][1].includes('data-anti-claude="1"')
      && scripts[0][2].trim() === ''
      && scripts[1][1].includes('src="public-demo/entry.mjs"')
      && scripts[1][2].trim() === '',
    'Unexpected executable HTML'
  );
  for (const [name, bytes] of files) {
    if (!name.endsWith('.js') && !name.endsWith('.mjs') && !name.endsWith('.css')) continue;
    const text = bytes.toString('utf8');
    ensure(!/\bfetch\s*\(|XMLHttpRequest|WebSocket|EventSource|\bnavigator\.|(?:globalThis|window)\.ksu|\/data\/adb|\/system\/bin|ksu:\/\/|from\s*['"]node:|\bimport\s*\(/.test(text), 'Host/network capability leaked: ' + name);
    for (const match of text.matchAll(/(?:import|export)\s+[\s\S]*?\bfrom\s*['"]([^'"]+)['"]/g)) {
      ensure(match[1].startsWith('.'), 'External module dependency: ' + name);
      const resolved = path.posix.normalize(path.posix.join(path.posix.dirname(name), match[1]));
      ensure(files.has(resolved), 'Missing or forbidden module: ' + resolved);
    }
    ensure(!/url\(\s*['"]?(?:https?:|\/\/)/i.test(text), 'External CSS resource: ' + name);
  }
  const generated = files.get('public-demo/build-info.mjs').toString('utf8');
  ensure(generated === '// Generated from this exact build.\nexport const BUILD_INFO = Object.freeze(' + JSON.stringify(info) + ');\n', 'UI receipt does not match JSON');
}
async function collectFiles(directory, prefix = '') {
  const found = [];
  for (const entry of await fs.readdir(directory, { withFileTypes: true })) {
    const relative = prefix + entry.name;
    ensure(!entry.isSymbolicLink(), 'Symlink in publication: ' + relative);
    if (entry.isDirectory()) found.push(...await collectFiles(path.join(directory, entry.name), relative + '/'));
    else { ensure(entry.isFile(), 'Non-file in publication'); found.push(relative); }
  }
  return found.sort();
}
function compareFile(entry, bytes) {
  ensure(bytes.length === entry.bytes && sha(bytes) === entry.sha256, 'Published file digest mismatch: ' + entry.path);
}
export async function verifyDirectory(directory, { expectedSource, allowDirty = false, rootDir } = {}) {
  const actual = await collectFiles(directory);
  ensure(JSON.stringify(actual) === JSON.stringify([...PUBLIC_FILES, 'publication-files.json'].sort()), 'Unexpected or missing publication files');
  const manifestBytes = await fs.readFile(path.join(directory, 'publication-files.json'));
  const manifest = JSON.parse(manifestBytes);
  const files = new Map();
  for (const entry of manifest.files ?? []) {
    ensure(PUBLIC_FILES.includes(entry.path), 'Forbidden publication path');
    const bytes = await fs.readFile(path.join(directory, entry.path));
    compareFile(entry, bytes); files.set(entry.path, bytes);
  }
  const info = JSON.parse(files.get('demo-info.json'));
  checkReceipt(info, manifest, expectedSource, allowDirty);
  checkContent(files, info);
  if (rootDir) {
    for (const entry of manifest.sourceFiles) compareFile(entry, await fs.readFile(path.join(rootDir, entry.path)));
    for (const name of COPY_FILES) ensure(files.get(name).equals(await fs.readFile(path.join(rootDir, name))), 'Copied source differs: ' + name);
  }
  return { ok: true, sourceCommit: info.sourceCommit, sourceDirty: info.sourceDirty, revision: info.revision,
    manifestSha256: sha(manifestBytes), files: manifest.files.length, bytes: manifest.files.reduce((n, f) => n + f.bytes, 0) };
}
async function boundedGet(url) {
  const response = await fetch(url, { redirect: 'error', signal: AbortSignal.timeout(15000) });
  ensure(response.status === 200, 'HTTP ' + response.status + ' for ' + url);
  const limit = 512 * 1024;
  const declared = response.headers.get('content-length');
  ensure(declared === null || /^\d+$/.test(declared) && Number(declared) <= limit, 'Published file too large: ' + url);
  const reader = response.body.getReader();
  const chunks = [];
  let length = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      length += value.length;
      ensure(length <= limit, 'Published file too large: ' + url);
      chunks.push(Buffer.from(value));
    }
    return Buffer.concat(chunks, length);
  } finally {
    await reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}
export async function verifyLive(baseUrl, { expectedSource, expectedManifestSha256 } = {}) {
  const base = new URL(baseUrl);
  ensure(base.protocol === 'https:' && !base.username && !base.password && !base.search && !base.hash && base.pathname.endsWith('/'), 'Expected a fixed HTTPS site root');
  ensure(base.href === SITE_URL, 'Expected canonical demo URL');
  ensure(/^[0-9a-f]{40}$/.test(expectedSource ?? '') && /^[0-9a-f]{64}$/.test(expectedManifestSha256 ?? ''), 'Live verification requires trusted source and manifest identities');
  const manifestBytes = await boundedGet(new URL('publication-files.json', base));
  ensure(sha(manifestBytes) === expectedManifestSha256, 'Live manifest has not reached the expected build');
  const manifest = JSON.parse(manifestBytes);
  samePaths(manifest.files, PUBLIC_FILES, 'Public files');
  const files = new Map();
  for (const entry of manifest.files) {
    const bytes = await boundedGet(new URL(entry.path, base));
    compareFile(entry, bytes); files.set(entry.path, bytes);
  }
  const info = JSON.parse(files.get('demo-info.json'));
  checkReceipt(info, manifest, expectedSource, false);
  checkContent(files, info);
  return { ok: true, url: base.href, sourceCommit: info.sourceCommit, revision: info.revision, manifestSha256: expectedManifestSha256, files: manifest.files.length };
}
function arg(name) { const i = process.argv.indexOf(name); return i < 0 ? undefined : process.argv[i + 1]; }
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const live = arg('--url');
  const action = live
    ? verifyLive(live, { expectedSource: arg('--source-sha'), expectedManifestSha256: arg('--manifest-sha') })
    : verifyDirectory(arg('--directory'), { expectedSource: arg('--source-sha'), allowDirty: process.argv.includes('--allow-dirty'), rootDir: arg('--source-root') });
  action.then(result => console.log(JSON.stringify(result, null, 2)))
    .catch(error => { console.error(error.message); process.exitCode = 1; });
}
