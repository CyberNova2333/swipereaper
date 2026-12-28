// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { test, before, after } from 'node:test';
import fs from 'node:fs/promises';
import path from 'node:path';
import os from 'node:os';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createDemoClient } from '../public-demo/client.mjs';
import { buildPublicDemo } from '../scripts/build-public-demo.mjs';
import { verifyDirectory, verifyLive } from '../scripts/verify-public-demo.mjs';
import { INPUT_FILES, PUBLIC_FILES, ROBOTS_TXT, SITE_URL } from '../scripts/public-demo-files.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const lists = s => ({
  mode: s.config.mode, allowSystemApps: s.config.allowSystemApps,
  whitelist: s.whitelist, blacklist: s.blacklist,
});

test('sample state uses the shared contract and returned objects cannot mutate it', async () => {
  const client = createDemoClient();
  const original = await client.call('status-lite');
  assert.equal(original.daemon.pid, 0);
  assert.equal(original.config.delayMs, 800);
  assert.deepEqual(original.whitelist, ['com.example.music', 'com.example.notes']);
  original.config.delayMs = 9000;
  original.whitelist.push('com.example.attack');
  assert.equal((await client.call('status-lite')).config.delayMs, 800);
  assert.equal((await client.call('apps')).apps.length, 9);
  const second = createDemoClient();
  await client.call('set-paused', 'true');
  assert.equal((await client.call('status-lite')).daemon.paused, true);
  assert.equal((await second.call('status-lite')).daemon.paused, false);
});

test('sample config commits once and stale revisions preserve the applied state', async () => {
  const client = createDemoClient();
  const s = await client.call('status-lite');
  const desired = { ...s.config, delayMs: 1200, mode: 'blacklist' };
  const saved = await client.call('apply-config', s.configRevision, desired);
  assert.equal(saved.changed, true);
  assert.equal(saved.config.delayMs, 1200);
  await assert.rejects(client.call('apply-config', s.configRevision, s.config),
    error => error.code === 'CONFIG_CONFLICT' && error.config.delayMs === 1200);
  await assert.rejects(client.call('apply-config', saved.configRevision, { ...desired, delayMs: 1 }));
  assert.equal((await client.call('status-lite')).config.delayMs, 1200);
});

test('sample lists reject stale writes, unsafe package names and protected apps', async () => {
  const client = createDemoClient();
  const baseline = lists(await client.call('status-lite'));
  const desired = { whitelist: ['com.example.reader'], blacklist: ['com.example.puzzle'] };
  const saved = await client.call('apply-lists', baseline, desired);
  assert.equal(saved.changed, true);
  await assert.rejects(client.call('apply-lists', baseline, desired), e => e.code === 'LISTS_CONFLICT');
  for (const pkg of ['com.android.systemui', 'com.example.launcher', 'com.example.keyboard', 'x;reboot']) {
    await assert.rejects(client.call('apply-lists', saved, { whitelist: [pkg], blacklist: [] }));
  }
  const state = await client.call('status-lite');
  assert.deepEqual(state.whitelist, desired.whitelist);
  assert.deepEqual(state.blacklist, desired.blacklist);
  await client.call('apply-config', state.configRevision, { ...state.config, mode: 'blacklist' });
  await assert.rejects(client.call('apply-lists', saved, desired), e => e.code === 'LISTS_CONFLICT');
});

test('only documented sample commands are accepted and the queue survives rejection', async () => {
  const client = createDemoClient();
  for (const command of ['exec', 'rm -rf /', 'status', 'stop-daemon', 'read-file', 'reboot', null]) {
    await assert.rejects(client.call(command));
  }
  await assert.rejects(client.call('set-paused', true));
  await assert.rejects(client.call('apps', 'unexpected'));
  const writes = [client.call('set-paused', 'true'), client.call('set-paused', 'false')];
  await Promise.all(writes);
  assert.equal((await client.call('status-lite')).daemon.paused, false);
  await client.call('clear-logs');
  assert.deepEqual(await client.call('activity'), { ok: true, history: [], logs: [] });
  await client.call('restart-daemon');
  assert.match((await client.call('activity')).logs[0], /没有启动进程/);
});

test('preferences and metadata stay in one sample instance and respect cancellation', async () => {
  const first = createDemoClient(), second = createDemoClient();
  first.preferenceStorage().setItem('theme', 'dark');
  assert.equal(first.preferenceStorage().getItem('theme'), 'dark');
  assert.equal(second.preferenceStorage().getItem('theme'), null);
  let batch;
  const found = await first.appMetadata(['com.example.notes'], { onBatch: result => { batch = result; } });
  assert.equal(found.get('com.example.notes').label, '星笺笔记');
  assert.equal(batch, found);
  const abort = new AbortController(); abort.abort();
  assert.equal((await first.appMetadata(['com.example.notes'], { signal: abort.signal })).size, 0);
});

let temporary, fixture, source, built, buildResult, counter = 0;
const gitEnv = { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' };
before(async () => {
  temporary = await fs.mkdtemp(path.join(os.tmpdir(), 'swipereaper-demo-test-'));
  fixture = path.join(temporary, 'source');
  await fs.mkdir(fixture);
  for (const name of INPUT_FILES) {
    await fs.mkdir(path.dirname(path.join(fixture, name)), { recursive: true });
    await fs.copyFile(path.join(root, name), path.join(fixture, name));
  }
  const git = args => execFileSync('git', args, { cwd: fixture, env: gitEnv, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  git(['init', '-q']);
  git(['add', '.']);
  git(['-c', 'commit.gpgsign=false', '-c', 'user.name=Test fixture', '-c', 'user.email=test@example.invalid', 'commit', '-qm', 'test fixture']);
  source = git(['rev-parse', 'HEAD']).trim();
  built = path.join(temporary, 'site');
  buildResult = await buildPublicDemo({ rootDir: fixture, outputDir: built, expectedSource: source });
});
after(async () => { if (temporary) await fs.rm(temporary, { recursive: true, force: true }); });
async function copyBuild() {
  const target = path.join(temporary, 'altered-' + (++counter));
  await fs.cp(built, target, { recursive: true });
  return target;
}

test('public build is source-bound, deterministic and contains only the approved bytes', async () => {
  assert.equal(buildResult.sourceDirty, false);
  assert.equal(buildResult.sourceCommit, source);
  const verified = await verifyDirectory(built, { expectedSource: source, rootDir: fixture });
  assert.equal(verified.files, PUBLIC_FILES.length);
  const next = await buildPublicDemo({ rootDir: fixture, outputDir: path.join(temporary, 'same'), expectedSource: source });
  assert.equal(next.manifestSha256, verified.manifestSha256);
  const html = await fs.readFile(path.join(built, 'index.html'), 'utf8');
  assert.match(html, /connect-src 'none'/);
  assert.match(html, /blob\/[0-9a-f]{40}\/README.md/);
  assert.doesNotMatch(html, /\/internal\/|native-entry.mjs/);
  assert.equal(await fs.readFile(path.join(built, 'CNAME'), 'utf8'), 'swipereaper.cbnv.me\n');
  const robots = await fs.readFile(path.join(built, 'robots.txt'), 'utf8');
  assert.equal(robots, ROBOTS_TXT);
  assert.deepEqual(robots.trimEnd().split('\n\n'), [
    'User-agent: ClaudeBot\nDisallow: /',
    'User-agent: Claude-SearchBot\nDisallow: /',
    'User-agent: Claude-User\nDisallow: /',
    'User-agent: Claude-Web\nDisallow: /',
    'User-agent: anthropic-ai\nDisallow: /',
    'User-agent: *\nAllow: /',
  ]);
  assert.equal(JSON.parse(await fs.readFile(path.join(built, 'demo-info.json'))).publicUrl, SITE_URL);
  await assert.rejects(buildPublicDemo({ rootDir: fixture, outputDir: built }), /already exists/);
  await assert.rejects(buildPublicDemo({ rootDir: fixture, outputDir: path.join(temporary, 'wrong'), expectedSource: '0'.repeat(40) }), /Source commit mismatch/);
});

test('verification rejects changed bytes, missing licenses, native extras and symlinks', async () => {
  const altered = await copyBuild();
  await fs.appendFile(path.join(altered, 'public-demo/client.mjs'), '\n// altered\n');
  await assert.rejects(verifyDirectory(altered), /digest mismatch/);
  const missing = await copyBuild();
  await fs.rm(path.join(missing, 'LICENSE'));
  await assert.rejects(verifyDirectory(missing), /missing publication files/);
  const native = await copyBuild();
  await fs.writeFile(path.join(native, 'api.mjs'), 'native bridge');
  await assert.rejects(verifyDirectory(native), /Unexpected/);
  const linked = await copyBuild();
  await fs.rm(path.join(linked, 'LICENSE'));
  await fs.symlink(path.join(built, 'LICENSE'), path.join(linked, 'LICENSE'));
  await assert.rejects(verifyDirectory(linked), /Symlink/);
  await assert.rejects(verifyDirectory(built, { expectedSource: '0'.repeat(40) }), /Source commit mismatch/);
});

test('a different CNAME is rejected even when its public digest is recomputed', async () => {
  const altered = await copyBuild();
  const bytes = Buffer.from('other.example.invalid\n');
  await fs.writeFile(path.join(altered, 'CNAME'), bytes);
  const manifestPath = path.join(altered, 'publication-files.json');
  const manifest = JSON.parse(await fs.readFile(manifestPath));
  const entry = manifest.files.find(file => file.path === 'CNAME');
  entry.bytes = bytes.length;
  entry.sha256 = createHash('sha256').update(bytes).digest('hex');
  await fs.writeFile(manifestPath, JSON.stringify(manifest, null, 2) + '\n');
  await assert.rejects(verifyDirectory(altered), /Unexpected CNAME/);
});

test('a tampered robots.txt is rejected even when its public digest is recomputed', async () => {
  const altered = await copyBuild();
  const bytes = Buffer.from('User-agent: *\nAllow: /\n');
  await fs.writeFile(path.join(altered, 'robots.txt'), bytes);
  const manifestPath = path.join(altered, 'publication-files.json');
  const manifest = JSON.parse(await fs.readFile(manifestPath));
  const entry = manifest.files.find(file => file.path === 'robots.txt');
  entry.bytes = bytes.length;
  entry.sha256 = createHash('sha256').update(bytes).digest('hex');
  await fs.writeFile(manifestPath, JSON.stringify(manifest, null, 2) + '\n');
  await assert.rejects(verifyDirectory(altered), /Unexpected robots\.txt/);
});

test('local dirty review cannot silently become a release build', async () => {
  await fs.appendFile(path.join(fixture, 'public-demo/demo.css'), '\n/* local review */\n');
  await assert.rejects(buildPublicDemo({ rootDir: fixture, outputDir: path.join(temporary, 'dirty-denied') }), /clean checkout/);
  const target = path.join(temporary, 'dirty-review');
  const result = await buildPublicDemo({ rootDir: fixture, outputDir: target, expectedSource: source, allowDirty: true });
  assert.equal(result.sourceDirty, true);
  await assert.rejects(verifyDirectory(target), /Dirty build/);
  assert.equal((await verifyDirectory(target, { allowDirty: true })).sourceDirty, true);
});

test('live verification requires an exact fixed URL and external trusted identities', async () => {
  for (const url of ['http://example.invalid/', 'https://example.invalid/?x=1', 'https://user@example.invalid/']) {
    await assert.rejects(verifyLive(url, { expectedSource: source, expectedManifestSha256: buildResult.manifestSha256 }), /fixed HTTPS/);
  }
  for (const url of ['https://example.invalid/', 'https://cybernova2333.github.io/swipereaper/', SITE_URL + 'swipereaper/']) {
    await assert.rejects(verifyLive(url), /canonical demo URL/);
  }
  await assert.rejects(verifyLive(SITE_URL), /trusted source and manifest/);
});
