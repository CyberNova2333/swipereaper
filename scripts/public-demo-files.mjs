// SPDX-License-Identifier: AGPL-3.0-only
export const REPOSITORY = 'https://github.com/CyberNova2333/swipereaper';
export const SITE_URL = 'https://swipereaper.cbnv.me/';
export const COPY_FILES = Object.freeze([
  'module/webroot/app.mjs', 'module/webroot/contract.mjs', 'module/webroot/style.css',
  'public-demo/anti-claude.js', 'public-demo/client.mjs', 'public-demo/entry.mjs', 'public-demo/demo.css',
  'LICENSE', 'LICENSE-ADDITIONAL_TERMS-zh-CN.md', 'LICENSE-ADDITIONAL_TERMS-en.md',
  'ASSETS_LICENSES.md', 'IMPLEMENTATION-GUIDE.zh-en.md',
]);
export const GENERATED_FILES = Object.freeze([
  '.nojekyll', 'CNAME', 'robots.txt', 'index.html', 'demo-info.json', 'public-demo/build-info.mjs',
]);
export const PUBLIC_FILES = Object.freeze([...COPY_FILES, ...GENERATED_FILES].sort());
export const INPUT_FILES = Object.freeze([...COPY_FILES, 'module/webroot/index.html',
  'scripts/build-public-demo.mjs', 'scripts/verify-public-demo.mjs', 'scripts/public-demo-files.mjs',
].sort());
export const CSP = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";
export const BLOCKED_CRAWLERS = Object.freeze([
  'ClaudeBot', 'Claude-SearchBot', 'Claude-User', 'Claude-Web', 'anthropic-ai',
]);
export const ROBOTS_TXT = BLOCKED_CRAWLERS.map(agent => `User-agent: ${agent}\nDisallow: /\n`).join('\n') + '\nUser-agent: *\nAllow: /\n';
