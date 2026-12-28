(() => {
  if (window !== window.top) return;

  const accountSelector = 'a[href*="myaccount.google.com"]';
  const appsSelector =
    'a[href*="about/products"], [aria-label="Google apps"], [title="Google apps"]';
  const interactive = 'a, button, [role="button"]';

  function hide(element) {
    const target = element.closest(interactive) || element;
    target.style.setProperty('display', 'none', 'important');
  }

  function scan(root) {
    if (!(root instanceof Element)) return;
    if (root.matches(accountSelector) || root.matches(appsSelector)) hide(root);
    for (const element of root.querySelectorAll(`${accountSelector}, ${appsSelector}`)) hide(element);
  }

  function mount() {
    if (!document.body) return;

    scan(document.documentElement);
    new MutationObserver((records) => {
      for (const record of records) {
        for (const node of record.addedNodes) scan(node);
      }
    }).observe(document.body, { childList: true, subtree: true });

    if (location.hostname !== 'mail.google.com') return;

    let unreadCount;
    let missingSince;
    // <unread-parse>
    function parseInboxCount(text) {
      // Decimal digit blocks contain consecutive groups of ten code points.
      const normalized = String(text || '').replace(/\p{Nd}/gu, (digit) => {
        const code = digit.codePointAt(0);
        let start = code;
        while (start > 0 && /\p{Nd}/u.test(String.fromCodePoint(start - 1))) start--;
        return String((code - start) % 10);
      });
      const match = /[0-9](?:[0-9,\u066c\u00a0\u202f]*[0-9])?/.exec(normalized);
      return match ? Number(match[0].replace(/[^0-9]/g, '')) : 0;
    }
    // </unread-parse>
    function findInboxLink() {
      const links = [...document.querySelectorAll('a[href$="#inbox"]')];
      const inNav = links.find((link) => link.closest('[role="navigation"], .aeN, .wT'));
      if (inNav || links.length === 1) return inNav || links[0];
      // Fallback for markup changes: any navigation entry labelled "Inbox".
      return document.querySelector('[role="navigation"] [aria-label^="Inbox"], [role="navigation"] a[title^="Inbox"]');
    }
    function inboxUnread() {
      // Only the Inbox sidebar entry counts; other labels (Spam, Drafts, ...) are ignored.
      const link = findInboxLink();
      if (!link) return undefined;
      return parseInboxCount(`${link.getAttribute('aria-label') || ''} ${link.textContent || ''}`);
    }
    // New mail is named from the Inbox list Gmail already shows; nothing is requested or stored.
    // Rows can appear shortly before or after the sidebar count goes up, so remember when each
    // unread row was first seen and give a late row a moment to arrive.
    const NEW_ROW_MS = 30000;
    const ROW_WAIT_MS = 2000;
    const firstSeen = new Map();
    let listSeen = false;
    let waitingSince;
    function inboxRows() {
      // Other views and further Inbox pages list older mail. Gmail keeps inactive tabs hidden.
      if (!/^(#(inbox\/?)?)?$/.test(location.hash)) return undefined;
      if (!document.querySelector('[role="main"]')) return undefined;
      return [...document.querySelectorAll('[role="main"] tr.zA')]
        .filter((row) => row.getClientRects().length > 0);
    }
    function describeRow(row) {
      const senders = row.querySelectorAll('.yW .zF[email]');
      const people = senders.length ? senders : row.querySelectorAll('.yW [email]');
      const person = people[people.length - 1];
      const sender = (person?.getAttribute('name') || person?.textContent || '').trim();
      const subject = (row.querySelector('.bog')?.textContent || '').trim();
      const id = row.querySelector('[data-legacy-last-message-id]')?.getAttribute('data-legacy-last-message-id');
      return { key: id || `${sender}\n${subject}`, sender, subject };
    }
    function findNewMail(rows) {
      const now = Date.now();
      let newest = null;
      // Unread rows in the first list Gmail shows are old mail, unless nothing was unread.
      if (unreadCount === 0) listSeen = true;
      for (const row of rows) {
        if (!row.classList.contains('zE')) continue;
        const mail = describeRow(row);
        if (!firstSeen.has(mail.key)) firstSeen.set(mail.key, listSeen ? now : -Infinity);
        // The list is sorted newest first.
        if (!newest && mail.sender && now - firstSeen.get(mail.key) < NEW_ROW_MS) {
          newest = { sender: mail.sender, subject: mail.subject };
        }
      }
      if (rows.length) listSeen = true;
      return newest;
    }
    function syncUnreadCount() {
      const rows = inboxRows();
      const mail = rows ? findNewMail(rows) : null;
      const found = inboxUnread();
      // Sidebar not rendered yet: keep the last known value instead of falling back to the tab title,
      // because the title shows the count of whichever view is open.
      if (found === undefined) {
        missingSince ??= Date.now();
        if (Date.now() - missingSince > 60000 && missingSince !== -1) {
          missingSince = -1;
          console.warn('GmailDock: could not find the Inbox entry; the unread badge may be out of date.');
        }
        return;
      }
      missingSince = undefined;
      if (!Number.isSafeInteger(found) || found === unreadCount) {
        waitingSince = undefined;
        return;
      }
      const newMail = unreadCount !== undefined && found > unreadCount;
      if (newMail && rows && !mail) {
        if (waitingSince === undefined) {
          waitingSince = Date.now();
          setTimeout(syncUnreadCount, ROW_WAIT_MS + 50);
        }
        if (Date.now() - waitingSince < ROW_WAIT_MS) return;
      }
      waitingSince = undefined;
      unreadCount = found;
      // A row is announced once; the next message must not reuse it.
      if (newMail) for (const key of firstSeen.keys()) firstSeen.set(key, -Infinity);
      const report = { count: found, mail: newMail ? mail : null };
      window.__TAURI__.core.invoke('set_unread_count', report).catch((error) => {
        console.warn('Could not set GmailDock unread badge:', error);
      });
    }
    // Gmail changes the page constantly (typing, animations), so look at most every 500 ms
    // instead of on every change. The first change still schedules a check, so a new count is
    // reported within half a second.
    const SYNC_DELAY_MS = 500;
    let syncScheduled = false;
    function scheduleSync() {
      if (syncScheduled) return;
      syncScheduled = true;
      setTimeout(() => {
        syncScheduled = false;
        syncUnreadCount();
      }, SYNC_DELAY_MS);
    }
    new MutationObserver(scheduleSync).observe(document.body, { childList: true, subtree: true, characterData: true });
    syncUnreadCount();
    setInterval(syncUnreadCount, 5000);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mount, { once: true });
  } else {
    mount();
  }
})();
