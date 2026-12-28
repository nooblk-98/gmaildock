// Mounts injected.js against a Gmail-shaped DOM to catch errors that only appear at runtime.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { JSDOM } from 'jsdom';

const source = readFileSync(
  fileURLToPath(new URL('../src-tauri/src/injected.js', import.meta.url)),
  'utf8',
);
const html = `<!doctype html>
<html>
  <body>
    <div role="navigation">
      <a href="https://mail.google.com/mail/u/0/#inbox" aria-label="Inbox 42 unread">Inbox</a>
    </div>
    <a href="https://myaccount.google.com/" aria-label="Manage your Google Account">Account</a>
    <a href="https://www.google.com/intl/en/about/products" aria-label="Google apps">Apps</a>
  </body>
</html>`;

const dom = new JSDOM(html, {
  url: 'https://mail.google.com/mail/u/0/#inbox',
  runScripts: 'outside-only',
  pretendToBeVisual: true,
});
const { window } = dom;
const invokes = [];

window.__TAURI__ = {
  core: {
    invoke: async (command, args) => {
      invokes.push({ command, args });
      return undefined;
    },
  },
};

window.eval(source);
await new Promise((resolve) => setTimeout(resolve, 100));

const unread = invokes.find((call) => call.command === 'set_unread_count');
assert(unread, 'injected.js did not report the unread count');
assert.equal(unread.args.count, 42);

const account = window.document.querySelector('a[href*="myaccount.google.com"]');
assert.equal(account.style.display, 'none', 'account link was not hidden');

const apps = window.document.querySelector('a[href*="about/products"]');
assert.equal(apps.style.display, 'none', 'Google apps link was not hidden');

assert.equal(window.document.querySelector('#gmaildock-controls'), null, 'no page UI should be injected');
assert.equal(window.__gmaildockOpenSettings, undefined, 'settings no longer live in the page');

// The unread count is checked at most every 500 ms when Gmail changes the page, and a new count
// must still arrive quickly: that report is what triggers new mail notifications.
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const inbox = window.document.querySelector('a[href$="#inbox"]');
const counts = () => invokes.filter((call) => call.command === 'set_unread_count').map((call) => call.args.count);
function setUnread(count) {
  inbox.setAttribute('aria-label', `Inbox ${count} unread`);
  inbox.textContent = `Inbox ${count}`;
}
let lookups = 0;
const querySelectorAll = window.document.querySelectorAll.bind(window.document);
window.document.querySelectorAll = (selector) => {
  if (selector === 'a[href$="#inbox"]') lookups++;
  return querySelectorAll(selector);
};

// New mail: reported within the delay, and only once.
let started = Date.now();
setUnread(43);
while (!counts().includes(43) && Date.now() - started < 2000) await sleep(20);
assert(counts().includes(43), 'a new unread count was not reported');
assert(Date.now() - started < 900, `new unread count took ${Date.now() - started} ms`);
assert.equal(counts().filter((count) => count === 43).length, 1, 'the same count was reported twice');

// Page changes spread over time (typing, animations) cost a look every 500 ms, not one per
// change. Changes made in one go reach the observer as a single batch, so they are spaced out.
await sleep(600);
lookups = 0;
const scratch = window.document.createElement('div');
window.document.body.append(scratch);
for (let i = 0; i < 40; i++) {
  scratch.textContent = `typing ${i}`;
  await sleep(10);
}
await sleep(600);
assert(lookups >= 1 && lookups <= 3, `40 separate page changes caused ${lookups} inbox lookups`);

// A page that never stops changing must not starve the check.
const busy = setInterval(() => { scratch.textContent = `busy ${Date.now()}`; }, 50);
await sleep(200);
started = Date.now();
setUnread(44);
while (!counts().includes(44) && Date.now() - started < 3000) await sleep(20);
clearInterval(busy);
assert(counts().includes(44), 'the count was not reported while Gmail kept changing the page');
assert(Date.now() - started < 900, `count on a busy page took ${Date.now() - started} ms`);

// Reading mail lowers the count; that is reported too (and the native side stays quiet).
setUnread(40);
await sleep(700);
assert.equal(counts().at(-1), 40, 'a lower unread count was not reported');

window.close();
console.log('ui checks passed');
