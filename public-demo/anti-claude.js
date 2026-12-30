/*!
 * embedded-anti-claude-script (offline zero-network)
 * Copyright (c) 2026 CyberNova
 * SPDX-License-Identifier: LicenseRef-MITNC-1.1
 * Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE
 * License: https://github.com/CyberNova2333/embedded-anti-claude-script/blob/main/LICENSE
 */
(function (globalObj) {
'use strict';
const POLICY_VERSION = '2026-12-29';
const BLOCKED_USER_AGENTS = Object.freeze([
'ClaudeBot',
'Claude-SearchBot',
'Claude-User',
'Claude-Web',
'anthropic-ai',
]);
const BLOCKED_ASNS = Object.freeze([399358]);
const BLOCKED_IPV4_CIDRS = Object.freeze([
'160.79.104.0/21',
'153.61.208.0/20',
'153.61.224.0/22',
'216.73.216.0/22',
'34.152.124.140/32',
'34.153.21.190/32',
'34.162.27.34/32',
'34.162.86.102/32',
'34.162.90.102/32',
'34.162.111.78/32',
'34.162.153.71/32',
'34.162.191.81/32',
'34.162.230.222/32',
'34.162.244.71/32',
'34.186.252.4/32',
'136.79.143.251/32',
'136.83.20.215/32',
]);
const BLOCKED_IPV6_CIDRS = Object.freeze(['2607:6bc0::/48']);
const BLOCKED_CIDRS = Object.freeze([
...BLOCKED_IPV4_CIDRS,
...BLOCKED_IPV6_CIDRS,
]);
const BLOCKED_REFERRER_HOSTS = Object.freeze([
'claude.ai',
'claude.com',
'anthropic.com',
]);
const MAX_IP_INPUT_LEN = 128;
function parsePort(portStr) {
if (typeof portStr !== 'string' || !/^(?:0|[1-9][0-9]{0,4})$/.test(portStr)) return false;
const num = Number(portStr);
return num >= 0 && num <= 65535;
}
function normalizeIpInput(raw) {
if (typeof raw !== 'string') return null;
if (raw.length === 0 || raw.length > MAX_IP_INPUT_LEN) return null;
const trimmed = raw.trim();
if (trimmed.length === 0 || trimmed.length > MAX_IP_INPUT_LEN) return null;
if (!/^[0-9a-fA-F:.[\]]+$/.test(trimmed)) return null;
if (trimmed.startsWith('[')) {
const closeIdx = trimmed.indexOf(']');
if (closeIdx <= 1) return null;
const host = trimmed.slice(1, closeIdx);
const rest = trimmed.slice(closeIdx + 1);
if (rest.length > 0) {
if (!rest.startsWith(':') || !parsePort(rest.slice(1))) return null;
}
if (!host.includes(':') || host.includes('[') || host.includes(']')) {
return null;
}
return host;
}
if (trimmed.includes('[') || trimmed.includes(']')) return null;
const firstColon = trimmed.indexOf(':');
if (firstColon !== -1 && trimmed.indexOf(':', firstColon + 1) === -1) {
const host = trimmed.slice(0, firstColon);
const port = trimmed.slice(firstColon + 1);
if (!parsePort(port)) return null;
return host;
}
return trimmed;
}
function parseIpv4(input) {
if (typeof input !== 'string' || input.length === 0 || input.length > MAX_IP_INPUT_LEN) {
return null;
}
const parts = input.split('.');
if (parts.length !== 4) return null;
let value = 0;
for (let i = 0; i < 4; i++) {
const p = parts[i];
if (!/^(?:0|[1-9][0-9]{0,2})$/.test(p)) return null;
const n = Number(p);
if (n > 255) return null;
value = ((value << 8) | n) >>> 0;
}
return value;
}
function parseIpv6(input) {
if (typeof input !== 'string' || input.length === 0 || input.length > MAX_IP_INPUT_LEN) {
return null;
}
if (!input.includes(':')) return null;
if (input.includes(':::')) return null;
const dblIdx = input.indexOf('::');
if (dblIdx !== -1 && input.indexOf('::', dblIdx + 2) !== -1) return null;
const parseGroups = (segment) => {
if (segment === '') return [];
const tokens = segment.split(':');
if (tokens.length > 8) return null;
const out = [];
for (let i = 0; i < tokens.length; i++) {
const tok = tokens[i];
if (tok.includes('.')) {
if (i !== tokens.length - 1) return null;
const v4 = parseIpv4(tok);
if (v4 === null) return null;
out.push((v4 >>> 16) & 0xffff, v4 & 0xffff);
} else {
if (!/^[0-9a-fA-F]{1,4}$/.test(tok)) return null;
out.push(parseInt(tok, 16));
}
}
return out;
};
let groups;
if (dblIdx !== -1) {
const leftStr = input.slice(0, dblIdx);
const rightStr = input.slice(dblIdx + 2);
if (leftStr.includes('.')) return null;
const left = parseGroups(leftStr);
const right = parseGroups(rightStr);
if (!left || !right) return null;
const missing = 8 - (left.length + right.length);
if (missing < 1) return null;
groups = [...left];
for (let i = 0; i < missing; i++) groups.push(0);
groups.push(...right);
} else {
groups = parseGroups(input);
if (!groups || groups.length !== 8) return null;
}
return [
((groups[0] << 16) | groups[1]) >>> 0,
((groups[2] << 16) | groups[3]) >>> 0,
((groups[4] << 16) | groups[5]) >>> 0,
((groups[6] << 16) | groups[7]) >>> 0,
];
}
function parseIp(raw) {
const normalized = normalizeIpInput(raw);
if (normalized === null) return null;
if (!normalized.includes(':')) {
const v4 = parseIpv4(normalized);
return v4 === null ? null : { family: 4, v4 };
}
const words = parseIpv6(normalized);
if (words === null) return null;
if (words[0] === 0 && words[1] === 0 && words[2] === 0x0000ffff) {
return { family: 4, v4: words[3], v6Words: words };
}
return { family: 6, words };
}
function mask32(bits) {
if (bits <= 0) return 0;
if (bits >= 32) return 0xffffffff;
return (0xffffffff << (32 - bits)) >>> 0;
}
function compileCidr(cidr) {
if (typeof cidr !== 'string' || cidr.length === 0 || cidr.length > MAX_IP_INPUT_LEN) {
throw new Error('CIDR must be a bounded non-empty string');
}
const slash = cidr.indexOf('/');
if (slash <= 0 || cidr.indexOf('/', slash + 1) !== -1) {
throw new Error(`Invalid CIDR: ${cidr}`);
}
const addrStr = cidr.slice(0, slash);
const prefixStr = cidr.slice(slash + 1);
if (!/^(?:0|[1-9][0-9]{0,2})$/.test(prefixStr)) {
throw new Error(`Invalid CIDR prefix: ${cidr}`);
}
const prefix = Number(prefixStr);
if (!addrStr.includes(':')) {
const v4 = parseIpv4(addrStr);
if (v4 === null || prefix > 32) throw new Error(`Invalid IPv4 CIDR: ${cidr}`);
const mask = mask32(prefix);
return Object.freeze({ family: 4, net: (v4 & mask) >>> 0, mask, cidr });
}
const words = parseIpv6(addrStr);
if (words === null || prefix > 128) throw new Error(`Invalid IPv6 CIDR: ${cidr}`);
const masks = [
mask32(prefix),
mask32(prefix - 32),
mask32(prefix - 64),
mask32(prefix - 96),
];
const net = [
(words[0] & masks[0]) >>> 0,
(words[1] & masks[1]) >>> 0,
(words[2] & masks[2]) >>> 0,
(words[3] & masks[3]) >>> 0,
];
return Object.freeze({ family: 6, net, masks, cidr });
}
function matchCompiledCidr(parsedIp, compiled) {
if (!parsedIp || !compiled || typeof compiled !== 'object') return false;
if (compiled.family === 4) {
if (parsedIp.family !== 4 || typeof parsedIp.v4 !== 'number') return false;
return ((parsedIp.v4 & compiled.mask) >>> 0) === compiled.net;
}
if (compiled.family === 6) {
const w = parsedIp.family === 6 ? parsedIp.words : parsedIp.v6Words;
if (!Array.isArray(w) || w.length !== 4) return false;
const n = compiled.net;
const m = compiled.masks;
if (!Array.isArray(n) || !Array.isArray(m)) return false;
return (
((w[0] & m[0]) >>> 0) === n[0] &&
((w[1] & m[1]) >>> 0) === n[1] &&
((w[2] & m[2]) >>> 0) === n[2] &&
((w[3] & m[3]) >>> 0) === n[3]
);
}
return false;
}
const COMPILED_DEFAULT_V4 = Object.freeze(BLOCKED_IPV4_CIDRS.map(compileCidr));
const COMPILED_DEFAULT_V6 = Object.freeze(BLOCKED_IPV6_CIDRS.map(compileCidr));
function matchAnthropicIp(rawIp, extraCidrs = null) {
const parsed = parseIp(rawIp);
if (!parsed) return null;
if (parsed.family === 4) {
for (let i = 0; i < COMPILED_DEFAULT_V4.length; i++) {
if (matchCompiledCidr(parsed, COMPILED_DEFAULT_V4[i])) {
return COMPILED_DEFAULT_V4[i].cidr;
}
}
}
if (parsed.family === 6 || Array.isArray(parsed.v6Words)) {
for (let i = 0; i < COMPILED_DEFAULT_V6.length; i++) {
if (matchCompiledCidr(parsed, COMPILED_DEFAULT_V6[i])) {
return COMPILED_DEFAULT_V6[i].cidr;
}
}
}
if (Array.isArray(extraCidrs) && extraCidrs.length > 0) {
for (let i = 0; i < extraCidrs.length; i++) {
const entry = extraCidrs[i];
if (!entry) continue;
const compiled = typeof entry === 'string' ? compileCidr(entry) : entry;
if (matchCompiledCidr(parsed, compiled)) {
return typeof compiled.cidr === 'string' ? compiled.cidr : String(entry);
}
}
}
return null;
}
function isAnthropicIp(rawIp, extraCidrs = null) {
return matchAnthropicIp(rawIp, extraCidrs) !== null;
}
const MAX_UA_LEN = 2048;
const MAX_BRANDS = 32;
const MAX_REFERRER_LEN = 2048;
const LOWER_UA_TOKENS = Object.freeze(
BLOCKED_USER_AGENTS.map((token) => token.toLowerCase())
);
const BLOCKED_ASN_SET = new Set(BLOCKED_ASNS);
function normalizeAsn(raw) {
if (typeof raw === 'number') {
if (!Number.isInteger(raw) || raw <= 0 || raw > 4294967295) return null;
return raw;
}
if (typeof raw === 'string') {
const trimmed = raw.trim();
if (trimmed.length === 0 || trimmed.length > 16) return null;
const m = /^(?:AS)?([1-9][0-9]{0,9})$/i.exec(trimmed);
if (!m) return null;
const num = Number(m[1]);
if (!Number.isInteger(num) || num <= 0 || num > 4294967295) return null;
return num;
}
return null;
}
function isAnthropicAsn(raw) {
const asn = normalizeAsn(raw);
return asn !== null && BLOCKED_ASN_SET.has(asn);
}
function matchUserAgent(userAgent, brands = null) {
if (typeof userAgent === 'string' && userAgent.length > 0) {
const sample =
userAgent.length > MAX_UA_LEN ? userAgent.slice(0, MAX_UA_LEN) : userAgent;
const lower = sample.toLowerCase();
for (let i = 0; i < LOWER_UA_TOKENS.length; i++) {
if (lower.includes(LOWER_UA_TOKENS[i])) {
return {
blocked: true,
reason: 'user-agent',
matched: BLOCKED_USER_AGENTS[i],
};
}
}
}
if (Array.isArray(brands)) {
const limit = Math.min(brands.length, MAX_BRANDS);
for (let b = 0; b < limit; b++) {
const entry = brands[b];
const text =
typeof entry === 'string'
? entry
: entry && typeof entry.brand === 'string'
? entry.brand
: '';
if (!text) continue;
const lower = text.slice(0, 256).toLowerCase();
for (let i = 0; i < LOWER_UA_TOKENS.length; i++) {
if (lower.includes(LOWER_UA_TOKENS[i])) {
return {
blocked: true,
reason: 'user-agent-brand',
matched: BLOCKED_USER_AGENTS[i],
};
}
}
}
}
return { blocked: false, reason: null, matched: null };
}
function matchClientAddress({ ip = null, asn = null, extraCidrs = null } = {}) {
if (ip !== null && ip !== undefined && ip !== '') {
const cidr = matchAnthropicIp(String(ip), extraCidrs);
if (cidr !== null) {
return { blocked: true, reason: 'ip', matched: cidr };
}
}
if (asn !== null && asn !== undefined && asn !== '') {
const normalized = normalizeAsn(asn);
if (normalized !== null && BLOCKED_ASN_SET.has(normalized)) {
return { blocked: true, reason: 'asn', matched: `AS${normalized}` };
}
}
return { blocked: false, reason: null, matched: null };
}
function matchReferrer(referrer) {
if (typeof referrer !== 'string' || referrer.length === 0) {
return { blocked: false, reason: null, matched: null };
}
const sample =
referrer.length > MAX_REFERRER_LEN ? referrer.slice(0, MAX_REFERRER_LEN) : referrer;
let host;
try {
const u = new URL(sample);
if (u.protocol !== 'https:' && u.protocol !== 'http:') {
return { blocked: false, reason: null, matched: null };
}
host = u.hostname.toLowerCase().replace(/\.+$/, '');
} catch {
return { blocked: false, reason: null, matched: null };
}
if (!host) {
return { blocked: false, reason: null, matched: null };
}
for (let i = 0; i < BLOCKED_REFERRER_HOSTS.length; i++) {
const target = BLOCKED_REFERRER_HOSTS[i];
if (host === target || host.endsWith('.' + target)) {
return { blocked: true, reason: 'referrer', matched: target };
}
}
return { blocked: false, reason: null, matched: null };
}
function evaluateAccess({
userAgent = '',
brands = null,
ip = null,
asn = null,
referrer = '',
checkReferrer = false,
extraCidrs = null,
} = {}) {
const uaVerdict = matchUserAgent(userAgent, brands);
if (uaVerdict.blocked) return uaVerdict;
const addrVerdict = matchClientAddress({ ip, asn, extraCidrs });
if (addrVerdict.blocked) return addrVerdict;
if (checkReferrer) {
const refVerdict = matchReferrer(referrer);
if (refVerdict.blocked) return refVerdict;
}
return { blocked: false, reason: null, matched: null };
}
const DEFAULT_TIMEOUT_MS = 2500;
const MIN_TIMEOUT_MS = 200;
const MAX_TIMEOUT_MS = 10000;
const MAX_PROBE_BYTES = 4096;
const MAX_RESTORES_PER_WINDOW = 16;
const RESTORE_WINDOW_MS = 1000;
const GUARD_STATE = new WeakMap();
function isPlainConfigObject(value) {
if (!value || typeof value !== 'object') return false;
if (typeof value.nodeType === 'number') return false;
return Object.prototype.toString.call(value) === '[object Object]';
}
function readStringProp(obj, key) {
if (!obj) return null;
const val = obj[key];
return typeof val === 'string' && val.trim() !== '' ? val.trim() : null;
}
function readAsnProp(obj, key) {
if (!obj) return null;
const val = obj[key];
if (typeof val === 'number') return val;
if (typeof val === 'string' && val.trim() !== '') return val.trim();
return null;
}
function isScriptElement(node) {
if (!node || typeof node !== 'object') return false;
if (typeof node.nodeType === 'number' && node.nodeType !== 1) return false;
return tagOf(node) === 'SCRIPT' && typeof node.getAttribute === 'function';
}
function getOrCreateState(win, serverLabel) {
let state = GUARD_STATE.get(win);
if (!state) {
state = {
blocked: false,
script: null,
serverLabel,
restoring: false,
observer: null,
windowStart: 0,
restoreCount: 0,
retryTimer: null,
probed: false,
domHooked: false,
lateDomHooked: false,
};
GUARD_STATE.set(win, state);
}
return state;
}
function parseBool(value, fallback = false) {
if (typeof value === 'boolean') return value;
if (typeof value === 'string') {
const v = value.trim().toLowerCase();
if (v === '1' || v === 'true' || v === 'yes') return true;
if (v === '0' || v === 'false' || v === 'no') return false;
}
return fallback;
}
function clampTimeout(value) {
if (value === null || value === undefined || typeof value === 'boolean') {
return DEFAULT_TIMEOUT_MS;
}
if (typeof value === 'string' && value.trim() === '') {
return DEFAULT_TIMEOUT_MS;
}
const n = Number(value);
if (!Number.isFinite(n)) return DEFAULT_TIMEOUT_MS;
return Math.max(MIN_TIMEOUT_MS, Math.min(MAX_TIMEOUT_MS, Math.round(n)));
}
function readMeta(doc, name) {
try {
const el = doc.querySelector(`meta[name="${name}"]`);
const content = el && typeof el.getAttribute === 'function' ? el.getAttribute('content') : null;
return typeof content === 'string' && content.trim() ? content.trim() : null;
} catch {
return null;
}
}
function sanitizeServerLabel(label) {
if (typeof label !== 'string') return 'nginx';
const cleaned = label.replace(/[\r\n\t\x00-\x1f\x7f]/g, '').trim().slice(0, 64);
return cleaned || 'nginx';
}
function tagOf(node) {
return node && typeof node.tagName === 'string' ? node.tagName.toUpperCase() : '';
}
function getNodes(parent) {
if (parent && parent.childNodes && typeof parent.childNodes.length === 'number') {
return Array.from(parent.childNodes);
}
if (parent && parent.children && typeof parent.children.length === 'number') {
return Array.from(parent.children);
}
return [];
}
function buildNginx403Nodes(doc, serverLabel) {
const head = doc.createElement('head');
const meta = doc.createElement('meta');
meta.setAttribute('charset', 'utf-8');
const title = doc.createElement('title');
title.textContent = '403 Forbidden';
head.appendChild(meta);
head.appendChild(title);
const body = doc.createElement('body');
body.setAttribute('data-anti-claude-403', '1');
const topCenter = doc.createElement('center');
const heading = doc.createElement('h1');
heading.textContent = '403 Forbidden';
topCenter.appendChild(heading);
const rule = doc.createElement('hr');
const bottomCenter = doc.createElement('center');
bottomCenter.textContent = serverLabel;
body.appendChild(topCenter);
body.appendChild(rule);
body.appendChild(bottomCenter);
return { head, body };
}
function replaceChildrenSafe(parent, nodes) {
if (typeof parent.replaceChildren === 'function') {
parent.replaceChildren(...nodes);
return;
}
while (parent.firstChild) {
parent.removeChild(parent.firstChild);
}
for (let i = 0; i < nodes.length; i++) {
parent.appendChild(nodes[i]);
}
}
function isIntact403(doc, serverLabel) {
const root = doc.documentElement;
if (!root || root.getAttribute('data-anti-claude-403') !== '1') return false;
if (root.attributes) {
const rootAttrs = Array.from(root.attributes);
for (let i = 0; i < rootAttrs.length; i++) {
const name = rootAttrs[i].name;
if (name !== 'lang' && name !== 'data-anti-claude-403') return false;
}
}
const rootNodes = getNodes(root);
if (rootNodes.length !== 2) return false;
const head = rootNodes[0];
const body = rootNodes[1];
if (tagOf(head) !== 'HEAD' || tagOf(body) !== 'BODY') return false;
if (body.getAttribute('data-anti-claude-403') !== '1') return false;
if (body.attributes && Array.from(body.attributes).length !== 1) return false;
const headNodes = getNodes(head);
if (headNodes.length !== 2) return false;
if (tagOf(headNodes[0]) !== 'META' || tagOf(headNodes[1]) !== 'TITLE') return false;
if (headNodes[1].textContent !== '403 Forbidden') return false;
const bodyNodes = getNodes(body);
if (bodyNodes.length !== 3) return false;
if (
tagOf(bodyNodes[0]) !== 'CENTER' ||
tagOf(bodyNodes[1]) !== 'HR' ||
tagOf(bodyNodes[2]) !== 'CENTER'
) {
return false;
}
const topChildren = getNodes(bodyNodes[0]);
if (topChildren.length !== 1 || tagOf(topChildren[0]) !== 'H1') return false;
if (topChildren[0].textContent !== '403 Forbidden') return false;
if (bodyNodes[2].textContent !== serverLabel) return false;
return true;
}
function renderNginx403(win = globalThis, options = {}) {
const doc = win && win.document;
if (!doc || !doc.documentElement) return false;
const serverLabel = sanitizeServerLabel(options.serverLabel);
try {
win.__ANTI_CLAUDE_BLOCKED__ = true;
} catch {
}
try {
if (typeof win.stop === 'function') win.stop();
} catch {
}
const root = doc.documentElement;
const state = getOrCreateState(win, serverLabel);
state.blocked = true;
state.serverLabel = serverLabel;
state.windowStart = 0;
state.restoreCount = 0;
if (state.retryTimer !== null) {
clearTimeout(state.retryTimer);
state.retryTimer = null;
}
const apply = () => {
if (state.restoring) return;
const now = Date.now();
if (now - state.windowStart > RESTORE_WINDOW_MS) {
state.windowStart = now;
state.restoreCount = 0;
}
if (state.restoreCount >= MAX_RESTORES_PER_WINDOW) {
if (state.retryTimer === null) {
const delay = Math.max(10, RESTORE_WINDOW_MS - (now - state.windowStart) + 1);
state.retryTimer = setTimeout(() => {
state.retryTimer = null;
if (!isIntact403(doc, state.serverLabel)) {
apply();
}
}, delay);
}
return;
}
if (state.retryTimer !== null) {
clearTimeout(state.retryTimer);
state.retryTimer = null;
}
state.restoreCount++;
state.restoring = true;
try {
const attrs = root.attributes ? Array.from(root.attributes) : [];
for (let i = 0; i < attrs.length; i++) {
const attrName = attrs[i].name;
if (attrName !== 'lang') {
try {
root.removeAttribute(attrName);
} catch {
}
}
}
root.setAttribute('data-anti-claude-403', '1');
const { head, body } = buildNginx403Nodes(doc, state.serverLabel);
replaceChildrenSafe(root, [head, body]);
try {
doc.title = '403 Forbidden';
} catch {
}
if (state.observer && typeof state.observer.takeRecords === 'function') {
try {
state.observer.takeRecords();
} catch {
}
}
} finally {
state.restoring = false;
}
};
apply();
if (!state.observer && typeof win.MutationObserver === 'function') {
try {
const observer = new win.MutationObserver(() => {
if (!state.restoring && !isIntact403(doc, state.serverLabel)) {
apply();
}
});
observer.observe(root, {
childList: true,
subtree: true,
attributes: true,
characterData: true,
});
state.observer = observer;
} catch {
}
}
if (!state.domHooked && doc.readyState === 'loading' && typeof doc.addEventListener === 'function') {
state.domHooked = true;
doc.addEventListener(
'DOMContentLoaded',
() => {
if (!isIntact403(doc, state.serverLabel)) apply();
},
{ once: true }
);
}
return true;
}
function readBrowserOptions(win = globalThis) {
const doc = win && win.document;
const existingState = win && typeof win === 'object' ? GUARD_STATE.get(win) : null;
let script =
existingState && isScriptElement(existingState.script) ? existingState.script : null;
if (!script && doc && isScriptElement(doc.currentScript)) {
script = doc.currentScript;
}
if (!script && doc && typeof doc.querySelector === 'function') {
try {
const candidate = doc.querySelector('script[data-anti-claude="1"]');
if (isScriptElement(candidate)) script = candidate;
} catch {
script = null;
}
}
if (script && win && typeof win === 'object') {
const state = existingState || getOrCreateState(win, 'nginx');
if (!state.script) state.script = script;
}
const attr = (name) => {
if (!script) return null;
const val = script.getAttribute(name);
return typeof val === 'string' && val.trim() !== '' ? val.trim() : null;
};
const globalCfg =
win && isPlainConfigObject(win.__ANTI_CLAUDE_CONFIG__) ? win.__ANTI_CLAUDE_CONFIG__ : null;
const globalClient =
win && isPlainConfigObject(win.__ANTI_CLAUDE_CLIENT__) ? win.__ANTI_CLAUDE_CLIENT__ : null;
const ip =
attr('data-client-ip') ||
(doc ? readMeta(doc, 'anti-claude-client-ip') : null) ||
readStringProp(globalClient, 'ip') ||
readStringProp(globalCfg, 'clientIp') ||
null;
const asn =
attr('data-client-asn') ||
(doc ? readMeta(doc, 'anti-claude-client-asn') : null) ||
readAsnProp(globalClient, 'asn') ||
readAsnProp(globalCfg, 'clientAsn') ||
null;
const ipEndpoint =
attr('data-ip-endpoint') ||
(doc ? readMeta(doc, 'anti-claude-ip-endpoint') : null) ||
readStringProp(globalCfg, 'ipEndpoint') ||
null;
const checkReferrer = parseBool(
attr('data-check-referrer') ?? (globalCfg ? globalCfg.checkReferrer : undefined),
false
);
const serverLabel = sanitizeServerLabel(
attr('data-server-label') || readStringProp(globalCfg, 'serverLabel') || 'nginx'
);
const timeoutMs = clampTimeout(
attr('data-timeout-ms') ?? (globalCfg ? globalCfg.timeoutMs : undefined)
);
return {
ip,
asn,
ipEndpoint,
checkReferrer,
serverLabel,
timeoutMs,
};
}
function runSyncGuard(win = globalThis, overrides = null) {
const opts = overrides ? { ...readBrowserOptions(win), ...overrides } : readBrowserOptions(win);
const nav = win && win.navigator ? win.navigator : {};
const doc = win && win.document ? win.document : {};
const verdict = evaluateAccess({
userAgent: typeof nav.userAgent === 'string' ? nav.userAgent : '',
brands:
nav.userAgentData && Array.isArray(nav.userAgentData.brands)
? nav.userAgentData.brands
: null,
ip: opts.ip,
asn: opts.asn,
referrer: typeof doc.referrer === 'string' ? doc.referrer : '',
checkReferrer: opts.checkReferrer,
});
if (verdict.blocked) {
renderNginx403(win, { serverLabel: opts.serverLabel });
}
return { verdict, options: opts };
}
function bootstrapGuard(win = globalThis, overrides = null) {
const { verdict, options } = runSyncGuard(win, overrides);
if (!win || typeof win !== 'object') {
return verdict;
}
const state = getOrCreateState(win, options.serverLabel);
const doc = win && win.document;
if (
!state.lateDomHooked &&
!verdict.blocked &&
doc &&
doc.readyState === 'loading' &&
typeof doc.addEventListener === 'function'
) {
state.lateDomHooked = true;
doc.addEventListener(
'DOMContentLoaded',
() => {
if (state.blocked) return;
const late = runSyncGuard(win, overrides);
},
{ once: true }
);
}
return verdict;
}
var api = Object.freeze({ version: POLICY_VERSION, offline: true, evaluateAccess, matchUserAgent, matchClientAddress, isAnthropicIp, isAnthropicAsn, renderNginx403, runSyncGuard, bootstrapGuard });
var existingDesc = Object.getOwnPropertyDescriptor(globalObj, "__antiClaudeGuard");
var alreadyInstalled = Boolean(existingDesc && existingDesc.configurable === false && existingDesc.value && existingDesc.value.version === POLICY_VERSION);
if (!alreadyInstalled && !existingDesc) {
try {
Object.defineProperty(globalObj, "__antiClaudeGuard", { value: api, writable: false, configurable: false });
} catch (_) {
try { globalObj.__antiClaudeGuard = api; } catch (_2) {}
}
}
if (!alreadyInstalled && globalObj && globalObj.document) {
bootstrapGuard(globalObj);
}
})(typeof window !== "undefined" ? window : globalThis);
