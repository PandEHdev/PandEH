// ==UserScript==
// @name         PandEH companion
// @namespace    pandeh
// @version      1.70
// @icon         __PANDEH_ICON__
// @description  Sends the gallery you are looking at to PandEH on this computer, so downloads link up and get their tags without PandEH searching the site.
// @match        https://e-hentai.org/*
// @match        https://exhentai.org/*
// @match        https://*.hath.network/archive/*
// @match        https://koakuma.moe/*
// @match        https://koakuma.si/*
// @match        https://panda.chaika.moe/*
// @match        https://hentainexus.com/*
// @grant        GM_xmlhttpRequest
// @grant        GM_setValue
// @grant        GM_getValue
// @grant        GM_info
// @grant        GM_registerMenuCommand
// @connect      127.0.0.1
// @connect      ehtracker.org
// @run-at       document-end
// @updateURL    http://127.0.0.1:__PANDEH_PORT__/pandeh.meta.js
// @downloadURL  http://127.0.0.1:__PANDEH_PORT__/pandeh.user.js?key=__PANDEH_KEY__
// ==/UserScript==

// Installed from PandEH (Settings → Browser companion), which fills in the
// port and key below, and its icon above. Only this computer is ever contacted, and only the
// gallery's own data is sent: link, titles, category, page count, tags, ratings (and, on
// Apply Changes in the favorites popup, that gallery's favorite note). The one exception is
// Send sign-in to PandEH, on your click in the userscript manager's menu.
//
// Options (the userscript manager's menu → PandEH companion options): sites to leave
// alone (any of them, from any one), the Likely and Newer version badges, and the port.

(function () {
  'use strict';
  const KEY = '__PANDEH_KEY__';

  // This script's version, sent with every request so PandEH can tell an old one.
  const ME = (typeof GM_info !== 'undefined' && GM_info.script && GM_info.script.version) || '';

  // ---- Options ------------------------------------------------------------------------

  // The port PandEH had when it installed this script.
  const INSTALLED_PORT = '__PANDEH_PORT__';
  function readOptions() {
    let o = null;
    try { o = JSON.parse(GM_getValue('options', '{}')); } catch (e) { /* none saved */ }
    o = o || {};
    return {
      off: Array.isArray(o.off) ? o.off : [],
      likely: o.likely !== false,
      newer: o.newer !== false,
      viaEh: o.viaEh !== false,
      // { port, installed }: kept only while the script is the one installed with `installed`.
      port: o.port && o.port.port ? o.port : null,
    };
  }
  const OPTIONS = readOptions();
  // A port set here gives way to PandEH's once the script is installed again from a
  // PandEH with another port.
  const PORT = OPTIONS.port && String(OPTIONS.port.installed) === INSTALLED_PORT ? String(OPTIONS.port.port) : INSTALLED_PORT;
  const BASE = 'http://127.0.0.1:' + PORT;
  // This site, as the options name it (one name for all of E-Hentai's archive servers).
  const SITE = /\.hath\.network$/.test(location.hostname) ? 'hath.network' : location.hostname.replace(/^www\./, '');

  // Sites whose sign-in can be sent to PandEH (Send sign-in to PandEH).
  const NEXUS = SITE === 'hentainexus.com';
  const SIGN_IN = SITE === 'e-hentai.org' || SITE === 'exhentai.org' || NEXUS;

  // The sites the script works on, as the options name them.
  const ALL_SITES = ['e-hentai.org', 'exhentai.org', 'hath.network', 'koakuma.moe', 'koakuma.si', 'panda.chaika.moe', 'hentainexus.com'];

  function openOptions() {
    const old = document.getElementById('peh-options');
    if (old) return old.remove();
    const box = document.createElement('div');
    box.id = 'peh-options';
    box.style.cssText = 'position:fixed;top:20px;right:20px;z-index:2147483647;width:400px;max-width:calc(100vw - 40px);padding:12px 14px;' +
      'background:#25272b;color:#e8e8e8;border:1px solid #555;border-radius:6px;box-shadow:0 4px 18px rgba(0,0,0,.5);' +
      'font:13px/1.45 sans-serif;text-align:left';
    function line(parent, tag, text, css) {
      const e = document.createElement(tag);
      if (text) e.textContent = text;
      if (css) e.style.cssText = css;
      parent.appendChild(e);
      return e;
    }
    function check(label, on, note) {
      const row = line(box, 'label', '', 'display:block;margin:6px 0;cursor:pointer');
      const c = line(row, 'input', '', 'margin:0 6px 0 0;vertical-align:middle');
      c.type = 'checkbox';
      c.checked = on;
      line(row, 'span', label);
      if (note) line(row, 'div', note, 'margin-left:20px;opacity:.7;font-size:12px');
      return c;
    }
    line(box, 'div', 'PandEH companion' + (ME ? ' ' + ME : ''), 'font-weight:bold;font-size:14px;margin-bottom:6px');
    // This site's sign-in to PandEH (not while the script is off here: nothing is sent then).
    if (SIGN_IN && OPTIONS.off.indexOf(SITE) < 0) {
      const srow = line(box, 'div', '', 'margin:4px 0 8px');
      const send = line(srow, 'button', 'Send sign-in to PandEH');
      const ssaid = line(srow, 'span', '', 'margin-left:8px');
      line(box, 'div', 'Your sign-in on this site (its cookies), saved in PandEH as if pasted under Sign-in' +
        (NEXUS ? '.' : ', for E-Hentai and ExHentai.') + ' Sent only to PandEH on this computer, only when you click.', 'opacity:.7;font-size:12px;margin:-4px 0 8px');
      send.addEventListener('click', function (e) {
        // A real click only: a page script pressing it gets nothing.
        if (!e.isTrusted) return;
        sendSignIn(function (t) { ssaid.textContent = t; });
      });
    }
    // Every site the script works on, each with its own switch (this page's marked).
    line(box, 'div', 'On these sites (off: nothing on its pages, and nothing sent to PandEH from them):', 'margin:6px 0 2px');
    const grid = line(box, 'div', '', 'display:grid;grid-template-columns:1fr 1fr;gap:0 10px;margin:0 0 6px 4px');
    const siteBoxes = ALL_SITES.map(function (h) {
      const row = line(grid, 'label', '', 'display:block;margin:2px 0;cursor:pointer;white-space:nowrap');
      const c = line(row, 'input', '', 'margin:0 6px 0 0;vertical-align:middle');
      c.type = 'checkbox';
      c.checked = OPTIONS.off.indexOf(h) < 0;
      line(row, 'span', h === 'hath.network' ? 'E-Hentai archive servers' : h, h === SITE ? 'font-weight:bold' : '');
      if (h === SITE) line(row, 'span', ' (this page)', 'opacity:.7;font-size:12px');
      return { host: h, box: c };
    });
    const likely = check('Likely marks, on listings and on a gallery\x27s own page', OPTIONS.likely, 'A gallery with the same title as one in your library, most often a copy from another site.');
    const newer = check('Newer version marks', OPTIONS.newer, 'A newer version of a gallery in your library, going by the site\x27s version history or the title.');
    const viaEh = check('Archive Download on ExHentai opens E-Hentai\x27s page', OPTIONS.viaEh, 'The same archives, with your GP and Credits shown. A gallery only ExHentai has goes back to its own page.');
    line(box, 'div', 'To turn off every listing mark: PandEH\x27s Settings → Browser companion.', 'opacity:.7;font-size:12px;margin:2px 0 8px');
    const prow = line(box, 'div', 'Port: ', 'margin:6px 0');
    const port = line(prow, 'input', '', 'width:80px;background:#1b1c1f;color:#e8e8e8;border:1px solid #666;padding:1px 4px');
    port.type = 'number';
    port.min = '1';
    port.max = '65535';
    port.placeholder = INSTALLED_PORT;
    port.value = PORT !== INSTALLED_PORT ? PORT : '';
    const test = line(prow, 'button', 'Test', 'margin-left:6px');
    const said = line(prow, 'span', '', 'margin-left:8px');
    line(box, 'div', 'Empty: ' + INSTALLED_PORT + ', PandEH\x27s when it installed this script. After changing the port in PandEH (Settings → Browser companion), set the same one here, or install the script again.', 'opacity:.7;font-size:12px');
    function chosenPort() {
      const n = parseInt(port.value, 10);
      return n >= 1 && n <= 65535 ? String(n) : '';
    }
    test.addEventListener('click', function () {
      const p = chosenPort() || INSTALLED_PORT;
      said.textContent = 'Asking…';
      GM_xmlhttpRequest({
        method: 'GET', url: 'http://127.0.0.1:' + p + '/api/ping', timeout: 5000,
        headers: { 'X-PandEH-Key': KEY, 'X-PandEH-Script': ME },
        onload: function (r) {
          let v = null;
          try { v = JSON.parse(r.responseText); } catch (e) { /* not JSON */ }
          said.textContent = r.status === 200 && v && v.app === 'PandEH' ? 'PandEH ' + v.version + ' answered.'
            : r.status === 403 ? 'PandEH answered, with another key: install the script again from it.'
            : 'Something else answered on port ' + p + '.';
        },
        onerror: function () { said.textContent = 'Nothing answered on port ' + p + '.'; },
        ontimeout: function () { said.textContent = 'Nothing answered on port ' + p + '.'; },
      });
    });
    const buttons = line(box, 'div', '', 'margin-top:10px;text-align:right');
    const cancel = line(buttons, 'button', 'Cancel', 'margin-left:6px');
    const save = line(buttons, 'button', 'Save and reload', 'margin-left:6px;font-weight:bold');
    cancel.addEventListener('click', function () { box.remove(); });
    save.addEventListener('click', function () {
      // Sites off that aren't in the list (an address this version doesn't know) stay off.
      const offNow = OPTIONS.off.filter(function (h) { return ALL_SITES.indexOf(h) < 0; })
        .concat(siteBoxes.filter(function (s) { return !s.box.checked; }).map(function (s) { return s.host; }));
      const p = chosenPort();
      GM_setValue('options', JSON.stringify({
        off: offNow,
        likely: likely.checked,
        newer: newer.checked,
        viaEh: viaEh.checked,
        port: p && p !== INSTALLED_PORT ? { port: p, installed: INSTALLED_PORT } : null,
      }));
      location.reload();
    });
    document.addEventListener('keydown', function esc(e) {
      if (e.key === 'Escape') { box.remove(); document.removeEventListener('keydown', esc); }
    });
    (document.body || document.documentElement).appendChild(box);
  }
  if (typeof GM_registerMenuCommand === 'function') GM_registerMenuCommand('PandEH companion options', openOptions);

  // ---- A PandEH button in the site's own top bar, opening the options ---------------
  //
  // Shown even where the script is turned off, so it can be turned back on from here.
  function navButton() {
    if (document.getElementById('peh-nav')) return;
    const open = function (e) { e.preventDefault(); e.stopPropagation(); openOptions(); };
    if (SITE === 'e-hentai.org' || SITE === 'exhentai.org') {
      // The row of links at the top (#nb, or whatever holds Front Page): one more at its end.
      let nb = document.getElementById('nb');
      if (!nb) {
        const front = Array.prototype.find.call(document.querySelectorAll('a'), function (x) { return /^Front\s*Page$/.test(x.textContent.trim()); });
        nb = front && front.parentNode && front.parentNode.parentNode;
      }
      if (!nb) return;
      const d = document.createElement('div');
      const a = document.createElement('a');
      a.id = 'peh-nav';
      a.href = '#';
      a.textContent = 'PandEH Script Settings';
      a.addEventListener('click', open);
      d.appendChild(a);
      nb.appendChild(d);
      // ExHentai's row is only as wide as its own links, and hides what wraps past it:
      // widened by the button when it went onto a line of its own.
      const first = nb.firstElementChild;
      if (first && d.offsetTop > first.offsetTop + 2) {
        nb.style.maxWidth = 'none';
        nb.style.width = (nb.offsetWidth + d.offsetWidth + 12) + 'px';
        nb.style.overflow = 'visible';
      }
    } else if (NEXUS) {
      // After Feedback in the navbar; the search box a little narrower to make room.
      const start = document.querySelector('nav.navbar .navbar-start');
      if (!start) return;
      const a = document.createElement('a');
      a.id = 'peh-nav';
      a.className = 'navbar-item';
      a.href = '#';
      const t = document.createElement('span');
      t.textContent = 'PandEH Script Settings';
      a.appendChild(t);
      a.addEventListener('click', open);
      start.appendChild(a);
      const search = document.getElementById('searchbox');
      if (search) search.style.width = '220px';
    } else if (SITE === 'panda.chaika.moe') {
      // After About in the navbar's first list (the quick search beside it takes the room left).
      const list = document.querySelector('#navbar > ul.navbar-nav');
      if (!list) return;
      const li = document.createElement('li');
      li.className = 'nav-item';
      const a = document.createElement('a');
      a.id = 'peh-nav';
      a.className = 'nav-link';
      a.href = '#';
      a.textContent = 'PandEH Script Settings';
      a.addEventListener('click', open);
      li.appendChild(a);
      list.appendChild(li);
    } else if (KOAKUMA.indexOf(SITE) >= 0) {
      // Koakuma draws the page itself: beside the RSS link,
      // dressed as it is (a copy of it, without the site's own handlers).
      const rss = Array.prototype.find.call(document.querySelectorAll('header a, nav a'), function (x) { return x.textContent.trim() === 'RSS'; });
      if (!rss) return;
      const a = rss.cloneNode(false);
      a.id = 'peh-nav';
      a.removeAttribute('aria-current');
      a.href = '#';
      a.textContent = 'PandEH Script Settings';
      a.addEventListener('click', open, true);
      rss.parentNode.insertBefore(a, rss.nextSibling);
    }
  }
  // The site's pages that draw themselves may draw the bar again: put it back when they do.
  const KOAKUMA = ['koakuma.moe', 'koakuma.si'];
  navButton();
  if (KOAKUMA.indexOf(SITE) >= 0) {
    let pending = false;
    new MutationObserver(function () {
      if (pending || document.getElementById('peh-nav')) return;
      pending = true;
      setTimeout(function () { pending = false; navButton(); }, 300);
    }).observe(document.documentElement, { childList: true, subtree: true });
  }

  // Turned off on this site: nothing more.
  if (OPTIONS.off.indexOf(SITE) >= 0) return;

  // ---- Reading the gallery page --------------------------------------------

  // An element's text without this script's own badges ("Likely" and the rest), which
  // must never become part of a title.
  function shown(e) {
    if (!e) return '';
    if (!e.querySelector || !e.querySelector('.peh-mark')) return e.textContent;
    const c = e.cloneNode(true);
    c.querySelectorAll('.peh-mark').forEach(function (b) { b.remove(); });
    return c.textContent;
  }

  function text(selector) {
    const e = document.querySelector(selector);
    return e ? shown(e).trim() : '';
  }

  function readGallery() {
    const m = location.pathname.match(/^\/g\/(\d+)\/([0-9a-f]+)/);
    if (!m) return null;
    let pages = 0;
    let size = null;
    let parent = '';
    document.querySelectorAll('#gdd tr').forEach(function (tr) {
      const k = tr.querySelector('.gdt1');
      const v = tr.querySelector('.gdt2');
      if (k && v && /^Length/.test(k.textContent)) pages = parseInt(v.textContent, 10) || 0;
      // "File Size: 45.67 MiB": the original files' total, in bytes.
      if (k && v && /^File Size/.test(k.textContent)) {
        const fs = v.textContent.match(/([\d.]+)\s*(KiB|MiB|GiB|KB|MB|GB)/i);
        if (fs) size = Math.round(parseFloat(fs[1]) * Math.pow(1024, { k: 1, m: 2, g: 3 }[fs[2][0].toLowerCase()]));
      }
      // "Parent: <a href=.../g/gid/token/>": the gallery this one is a newer version of.
      const p = v && v.querySelector('a[href*="/g/"]');
      if (k && p && /^Parent/.test(k.textContent)) parent = p.href;
    });
    // <a id="ta_female:big_breasts">: the full tag, spaces written as underscores.
    const tags = [];
    document.querySelectorAll('#taglist a[id^="ta_"]').forEach(function (a) {
      tags.push(a.id.slice(3).replace(/_/g, ' '));
    });
    // Who uploaded it (under the titles): kept as an uploader: tag.
    const uploader = text('#gdn a') || text('#gdn');
    if (uploader && uploader !== '(Disowned)') tags.push('uploader:' + uploader);
    // The uploader's own comment, shown first and marked "Uploader Comment" where the
    // others have their score and vote links: what the work is, who translated it.
    // Not there (no comment from the uploader): no description, rather than someone else's.
    let description = '';
    const first = document.querySelector('#cdiv .c1');
    if (first && /Uploader Comment/i.test(first.textContent)) {
      const body = first.querySelector('.c6') || document.querySelector('#comment_0');
      if (body) description = (body.innerText || body.textContent).trim();
    }
    let thumb = '';
    const cover = document.querySelector('#gd1 div');
    if (cover) {
      const u = (cover.getAttribute('style') || '').match(/url\(([^)]+)\)/);
      if (u) thumb = u[1].replace(/["']/g, '');
    }
    // Ratings: the average ("Average: 4.53" beside the stars), and yours when you rated it.
    // Plain yellow stars ("ir") are the average. Your rating colours them by how high it is:
    // red ("irr") 0.5-2, green ("irg") 2.5-4, blue ("irb") 4.5-5. Their position says how
    // many: 16 px to the left per star short of five, the lower row for a half star. Taken
    // only when colour and position agree.
    const avg = (text('#rating_label').match(/Average:\s*([\d.]+)/) || [])[1];
    let userRating = null;
    const stars = document.getElementById('rating_image');
    const bands = { irr: [0.5, 2], irg: [2.5, 4], irb: [4.5, 5] };
    const colour = stars ? stars.className.split(/\s+/).find(function (c) { return bands[c]; }) : null;
    if (colour) {
      const pos = (stars.style.backgroundPosition || '').match(/(-?\d+)px\s+(-?\d+)px/);
      if (pos) {
        const r = 5 + parseInt(pos[1], 10) / 16 - (parseInt(pos[2], 10) <= -21 ? 0.5 : 0);
        if (r >= bands[colour][0] && r <= bands[colour][1]) userRating = r;
      }
    }
    return {
      url: location.origin + '/g/' + m[1] + '/' + m[2] + '/',
      title: text('#gn'),
      title_jpn: text('#gj'),
      category: text('#gdc'),
      pages: pages,
      tags: tags,
      thumb: thumb,
      parent: parent,
      description: description,
      rating: avg ? parseFloat(avg) : null,
      user_rating: userRating,
      size: size,
    };
  }

  // ---- Talking to PandEH ------------------------------------------------


  // Whether version a ("1.33") is newer than b.
  function newer(a, b) {
    const x = String(a).split('.').map(Number), y = String(b).split('.').map(Number);
    for (let i = 0; i < Math.max(x.length, y.length); i++) {
      const d = (x[i] || 0) - (y[i] || 0);
      if (d) return d > 0;
    }
    return false;
  }

  // PandEH comes with a newer copy of this script: said after the status.
  function staleNote(v) {
    return v && v.script_version && ME && newer(v.script_version, ME)
      ? ' A newer version of this script (' + v.script_version + ') comes with PandEH:'
      : '';
  }

  // After a status line with staleNote: a link to update the script, the same install page
  // PandEH's Settings → Browser companion opens (the userscript manager asks first).
  function linkStale(el, v) {
    if (!staleNote(v)) return;
    const a = document.createElement('a');
    a.href = BASE + '/pandeh.user.js?key=' + KEY;
    a.target = '_blank';
    a.rel = 'noopener';
    a.textContent = 'update it';
    a.title = 'Opens the update in your userscript manager';
    a.style.cssText = 'margin-left:4px;text-decoration:underline;cursor:pointer';
    // The status line itself may open the gallery in PandEH on a click.
    a.addEventListener('click', function (e) { e.stopPropagation(); });
    el.appendChild(document.createTextNode(' '));
    el.appendChild(a);
  }

  function call(path, body, done) {
    GM_xmlhttpRequest({
      method: 'POST',
      url: BASE + path,
      headers: { 'Content-Type': 'application/json', 'X-PandEH-Key': KEY, 'X-PandEH-Script': ME },
      data: JSON.stringify(body),
      timeout: 15000,
      onload: function (r) {
        let v = null;
        try { v = JSON.parse(r.responseText); } catch (e) { /* not JSON */ }
        if (r.status !== 200) {
          done(null, (v && v.error) || ('PandEH answered ' + r.status));
        } else {
          done(v, null);
        }
      },
      onerror: function () { done(null, 'PandEH is not running, or the browser companion is off in its settings'); },
      ontimeout: function () { done(null, 'PandEH did not answer'); },
    });
  }

  // A gallery page's own gallery (`g`: its link, titles, pages …): what the library has of it.
  // `known`: "have", "older" (this is a newer version of one here), and, when nothing here is
  // linked to it, "likely" or "newer" by its title, unless the options turn those off.
  function askStatus(g, done) {
    call('/api/status', {
      url: g.url, parent: g.parent || '', newer: g.newer || [], origin: g.origin || '',
      title: g.title || '', title_jpn: g.title_jpn || '', pages: g.pages || 0,
    }, function (v, err) {
      if (v && ((v.known === 'likely' && !OPTIONS.likely) || (v.known === 'newer' && !OPTIONS.newer))) v.known = null;
      done(v, err);
    });
  }

  // ---- Torrents: handed to PandEH, which hands them to your torrent client -----------
  //
  // The .torrent is fetched here in the browser (signed in as you), its bytes sent to
  // PandEH, which keeps what it holds (never its tracker address: a personalized
  // torrent's carries your key) and puts it in your torrent client's watched folder or
  // feed. The download is linked to the gallery once a scan finds it complete.

  function toBase64(buf) {
    const b = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode.apply(null, b.subarray(i, i + 0x8000));
    return btoa(s);
  }

  // A file's bytes: this site's with fetch (its cookies), another's (E-Hentai's ehtracker.org)
  // through the userscript manager. A busy answer (503, Koakuma's) is tried once more.
  function torrentBytes(url, done, again) {
    let u;
    try { u = new URL(url, location.href); } catch (e) { return done(null, 'not a link'); }
    const retry = function (status) {
      if (status === 503 && !again) return setTimeout(function () { torrentBytes(url, done, true); }, 1500);
      done(null, 'the site answered ' + status);
    };
    if (u.origin === location.origin) {
      fetch(u.href, { credentials: 'include' })
        .then(function (r) { return r.ok ? r.arrayBuffer().then(function (b) { done(b, null); }) : retry(r.status); })
        .catch(function (e) { done(null, e.message); });
      return;
    }
    GM_xmlhttpRequest({
      method: 'GET', url: u.href, responseType: 'arraybuffer', timeout: 30000,
      onload: function (r) { if (r.status === 200) done(r.response, null); else retry(r.status); },
      onerror: function () { done(null, 'it could not be reached (allow ' + u.hostname + ' if your userscript manager asks)'); },
      ontimeout: function () { done(null, 'it did not answer'); },
    });
  }

  // Messages where no line of the page can hold them (a menu that closes): a box at the bottom.
  let toastEl = null;
  let toastTimer = 0;
  // The status line saying the gallery is in your library (or an older version is) opens
  // that gallery in PandEH when clicked, as the listing's badges do. Anything else
  // shown there later is plain text again.
  function openOnClick(el, v) {
    const id = v && v.known && v.id;
    el.style.cursor = id ? 'pointer' : '';
    el.style.textDecoration = id ? 'underline dotted' : '';
    el.title = id ? 'Open it in PandEH' : '';
    el.onclick = id ? function (e) {
      e.preventDefault();
      call('/api/open', { gallery_id: id, focus: true }, function (r, err) {
        toast(err ? 'PandEH: ' + err : 'Opened in PandEH');
      });
    } : null;
  }

  function toast(text) {
    if (!toastEl) {
      toastEl = document.createElement('div');
      toastEl.style.cssText = 'position:fixed;right:16px;bottom:16px;z-index:2147483647;max-width:480px;padding:8px 12px;' +
        'background:#25272b;color:#e8e8e8;border:1px solid #555;border-radius:6px;font:13px/1.4 sans-serif;box-shadow:0 4px 18px rgba(0,0,0,.5)';
      document.body.appendChild(toastEl);
    }
    toastEl.textContent = text;
    toastEl.style.display = 'block';
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { toastEl.style.display = 'none'; }, 15000);
  }

  // ---- Sign-in: the site's cookies to PandEH, on your click only ------------------
  //
  // Only from the userscript manager's menu (nothing on the page can press it), and only
  // the site's own sign-in cookies as this page has them: saved in PandEH as if pasted
  // under Sign-in (in Windows Credential Manager), and sent nowhere else.
  // `say` tells how it went (the options box's line, or a note in the corner).
  function sendSignIn(say) {
    say = say || toast;
    const names = NEXUS ? ['session'] : ['ipb_member_id', 'ipb_pass_hash', 'igneous', 'sk'];
    const have = {};
    document.cookie.split(';').forEach(function (c) {
      const i = c.indexOf('=');
      if (i < 0) return;
      const k = c.slice(0, i).trim();
      if (names.indexOf(k) >= 0) have[k] = c.slice(i + 1).trim();
    });
    if (NEXUS ? !have.session : !have.ipb_member_id || !have.ipb_pass_hash) {
      say('Not signed in on this page: sign in to ' + (NEXUS ? 'HentaiNexus' : 'E-Hentai') + ', then try again.');
      return;
    }
    say('Sending the sign-in to PandEH…');
    call('/api/signin', { site: NEXUS ? 'hentainexus' : 'e-hentai', cookies: have }, function (v, err) {
      say(err ? 'Not sent: ' + err : v.message);
    });
  }
  if (SIGN_IN && typeof GM_registerMenuCommand === 'function') {
    GM_registerMenuCommand('Send sign-in to PandEH', function () { sendSignIn(); });
  }

  // Fetch the torrent at `url` and send it with `p` (its gallery's link …), saying how it went.
  function sendTorrent(url, p, say, done) {
    say('Fetching the torrent…');
    torrentBytes(url, function (buf, err) {
      if (err) { done(); return say('Could not fetch the torrent: ' + err + '.'); }
      say('Sending to PandEH…');
      p.data = toBase64(buf);
      call('/api/torrent', p, function (v, e) {
        done();
        e = e || (v && v.error);
        if (e) return say('PandEH did not take it: ' + e + '.');
        say(v.have ? 'Downloaded already: linked ' + v.have + '.'
          : 'Handed to your torrent client (' + v.handed.join(' and ') + '): ' + v.name + '.' +
            (p.outdated ? ' An outdated torrent: made for an older version of this gallery.' : ''));
      });
    });
  }

  // "Send torrent to PandEH" for the torrent at `url`, put after `after`. `what()` gives the
  // gallery's link (and page data, outdated) when clicked. `opts.className`: the site's own
  // style for it; `opts.inMenu`: messages go to the box at the bottom.
  function torrentButton(after, url, what, opts) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = (opts && opts.className) || '';
    if (!b.className) b.style.cssText = 'margin-left:8px;font-size:11px;padding:0 6px;cursor:pointer';
    b.textContent = 'Send torrent to PandEH';
    b.title = 'Hand this torrent to your torrent client through PandEH, and link its download to this gallery';
    const st = document.createElement('span');
    st.style.cssText = 'margin-left:6px;font-size:12px';
    const say = function (text) { if (opts && opts.inMenu) toast(text); else st.textContent = text; };
    b.addEventListener('click', function (ev) {
      ev.preventDefault();
      ev.stopPropagation();
      const p = what();
      if (!p) return say('Could not tell which gallery this torrent is for.');
      b.disabled = true;
      sendTorrent(url, p, say, function () { b.disabled = false; });
    });
    after.parentNode.insertBefore(b, after.nextSibling);
    if (!(opts && opts.inMenu)) b.parentNode.insertBefore(st, b.nextSibling);
    return b;
  }

  function sentText(v) {
    if (v.status === 'linked') return 'Linked: ' + v.folder;
    if (v.status === 'refreshed') return 'Already linked; tags brought up to date.';
    return 'Not in your library yet: it will be linked when it is downloaded.';
  }

  // "Send to PandEH": link the gallery, or, when it is not clearly one in the
  // library, offer the closest ones to pick from. Messages go in `status`.
  function sendAndPick(g, status) {
    // With the page's own prefix, where it has one ("PandEH Status: " on E-Hentai).
    const say = function (msg) { status.textContent = (status.dataset.prefix || '') + msg; };
    say('Sending…');
    call('/api/gallery', { gallery: g }, function (v, err) {
      if (err) return say(err);
      if (v.status !== 'waiting') return say(sentText(v));
      call('/api/find', { gallery: g }, function (f, err2) {
        if (err2 || !f.galleries.length) return say(sentText(v));
        say('Which one is it? Click its name to link it; "open" shows its pages in PandEH to compare. (The first guess is open there already.)');
        f.galleries.forEach(function (l, i) {
          const row = document.createElement('div');
          row.style.cssText = 'margin-top:3px';
          const a = document.createElement('a');
          a.href = '#';
          a.style.cssText = 'text-decoration:underline';
          a.textContent = l.folder + ' (' + l.pages + 'p)' + (l.linked ? ' [linked]' : '');
          a.addEventListener('click', function (e2) {
            e2.preventDefault();
            call('/api/link', { gallery: g, gallery_id: l.id }, function (r, err3) {
              say(err3 || ('Linked: ' + r.folder));
            });
          });
          // Its pages as thumbnails in PandEH, brought to the front.
          const open = document.createElement('a');
          open.href = '#';
          open.style.cssText = 'margin-left:8px;opacity:0.8';
          open.textContent = '[open in PandEH]';
          open.title = 'Show this gallery\'s pages as thumbnails in PandEH';
          open.addEventListener('click', function (e3) {
            e3.preventDefault();
            call('/api/open', { gallery_id: l.id, focus: true }, function (r, err4) {
              if (err4) open.textContent = '[' + err4 + ']';
            });
          });
          row.appendChild(a);
          row.appendChild(open);
          status.appendChild(row);
          // The first guess opens at once, behind the browser, ready to compare.
          if (i === 0) call('/api/open', { gallery_id: l.id, focus: false }, function () {});
        });
        const later = document.createElement('div');
        later.style.marginTop = '3px';
        later.textContent = 'None of these: it will be linked when it is downloaded.';
        status.appendChild(later);
      });
    });
  }

  // ---- Listing pages: which galleries you have ----------------------------------------
  //
  // On a page listing galleries (search results, the front page, a tag's or uploader's
  // page, favorites, and the same on every site), each gallery is marked: a green "In
  // library" when a gallery in PandEH is linked to it, an amber "Likely" when one
  // has the same title (and page count, where the listing shows it), which is how the
  // sites that copy E-Hentai's galleries show up. PandEH is asked once for the
  // whole page; a page that adds galleries as you scroll is watched.

  // A link's gallery: [key, link to send] (one per gallery, whatever its link's form).
  function listedGallery(a) {
    const host = location.hostname.replace(/^www\./, '');
    let u;
    try { u = new URL(a.getAttribute('href'), location.href); } catch (e) { return null; }
    if (u.hostname.replace(/^www\./, '') !== host) return null;
    let m;
    if (host === 'e-hentai.org' || host === 'exhentai.org') {
      m = u.pathname.match(/^\/g\/(\d+)\/([0-9a-f]{10})\/?$/);
      return m ? [m[1], u.origin + '/g/' + m[1] + '/' + m[2] + '/'] : null;
    }
    if (KOAKUMA.indexOf(host) >= 0) {
      m = u.pathname.match(/^\/g\/(\d+)(?:\/([0-9a-f]+))?\/?$/);
      return m ? [m[1], u.origin + '/g/' + m[1] + (m[2] ? '/' + m[2] : '')] : null;
    }
    if (host === 'panda.chaika.moe') {
      m = u.pathname.match(/^\/(gallery|archive)\/(\d+)\/?$/);
      return m ? [m[1] + m[2], u.origin + '/' + m[1] + '/' + m[2] + '/'] : null;
    }
    if (host === 'hentainexus.com') {
      m = u.pathname.match(/^\/view\/(\d+)\/?$/);
      return m ? [m[1], u.origin + '/view/' + m[1]] : null;
    }
    return null;
  }

  // What PandEH said, by link, so a page drawn again needs no new question.
  const marked = {};
  const MARK_STYLE = {
    have: { text: 'In library', color: '#2e9e4f', outline: 'solid' },
    likely: { text: 'Likely', color: '#c98a00', outline: 'dashed' },
    newer: { text: 'Newer version', color: '#2f6fd0', outline: 'dashed' },
  };
  const MARK_TIP = {
    have: 'In your PandEH library: ',
    likely: 'Likely in your PandEH library (the same title): ',
    newer: 'A newer version of one in your PandEH library: ',
  };

  function markCard(card, titleEl, m) {
    const st = MARK_STYLE[m.mark];
    if (!st || (m.mark === 'likely' && !OPTIONS.likely) || (m.mark === 'newer' && !OPTIONS.newer)) return;
    // Marked already: kept, unless it turns out better known (Likely, then In library).
    const old = card.querySelector('.peh-mark');
    if (old) {
      if (old.dataset.mark === m.mark) return;
      old.remove();
    }
    card.style.outline = '3px ' + st.outline + ' ' + st.color;
    card.style.outlineOffset = '-3px';
    const b = document.createElement('span');
    b.className = 'peh-mark';
    b.dataset.mark = m.mark;
    b.textContent = st.text;
    b.title = MARK_TIP[m.mark] + m.folder + (m.id ? '\nClick to open it in PandEH' : '');
    b.style.cssText = 'display:inline-block;margin:0 4px 0 0;padding:0 5px;border-radius:3px;font:bold 11px/16px sans-serif;' +
      'color:#fff;vertical-align:middle;background:' + st.color + (m.id ? ';cursor:pointer' : '');
    // Clicked: the gallery in your library it is about, opened in PandEH (not the
    // site's page, though the badge sits in its link).
    if (m.id) {
      b.addEventListener('click', function (e) {
        e.preventDefault();
        e.stopPropagation();
        call('/api/open', { gallery_id: m.id, focus: true }, function (r, err) {
          toast(err ? 'PandEH: ' + err : 'Opened in PandEH: ' + m.folder);
        });
      }, true);
    }
    (titleEl || card).insertBefore(b, (titleEl || card).firstChild);
  }

  function scanListing() {
    let here = listedGallery({ getAttribute: function () { return location.pathname; } });
    // A Koakuma gallery's tabs (/g/<id>/torrents, /comments …) are its page too:
    // its links back to itself there are no listing (they marked its uploader box).
    if (!here && KOAKUMA.indexOf(location.hostname.replace(/^www\./, '')) >= 0) {
      const m = location.pathname.match(/^\/g\/(\d+)\//);
      if (m) here = [m[1], location.origin + '/g/' + m[1]];
    }
    // Every gallery link on the page, by gallery.
    const byKey = new Map();
    document.querySelectorAll('a[href]').forEach(function (a) {
      if (a.closest('.peh-mark, #peh-panel')) return;
      const g = listedGallery(a);
      if (!g || (here && g[0] === here[0])) return;
      if (!byKey.has(g[0])) byKey.set(g[0], { url: g[1], links: [] });
      byKey.get(g[0]).links.push(a);
    });
    // One link alone (a gallery page's Parent:) is not a listing.
    if (byKey.size < 2) return;
    const ask = [];
    byKey.forEach(function (g, key) {
      // Marked already (on an earlier look): nothing to do.
      if (g.links[0].closest('[data-peh-mark]')) return;
      // The gallery's card: up from its first link for as long as no other gallery's link comes
      // in. On a gallery page (a Parent: or newer version link), the link alone: anything
      // bigger may hold the page's own title.
      let card = g.links[0];
      for (let depth = 0; depth < (here ? 0 : 8); depth++) {
        const up = card.parentElement;
        if (!up || up === document.body) break;
        const other = Array.prototype.some.call(up.querySelectorAll('a[href]'), function (a) {
          const o = listedGallery(a);
          return o && o[0] !== key && !(here && o[0] === here[0]);
        });
        if (other) break;
        card = up;
      }
      if (card.dataset.pehMark) return;
      card.dataset.pehMark = '1';
      // Where the badge goes: the title, or in a table the cell with the link (a badge
      // straight in a row would be drawn outside the table).
      const titleEl = card.querySelector('.glink, [class*="title" i], [class*="caption" i], h1, h2, h3, h4') ||
        (card.tagName === 'TR' ? g.links[0].closest('td, th') : null);
      let title = titleEl ? shown(titleEl).trim() : '';
      if (!title) {
        g.links.forEach(function (a) {
          // The text shown first: a tooltip may be the other language's title (chaika's).
          const t = (shown(a).trim() || a.getAttribute('title') || '').trim();
          if (t.length > title.length) title = t;
        });
      }
      if (!title) {
        const img = card.querySelector('img[alt], img[title]');
        if (img) title = (img.getAttribute('alt') || img.getAttribute('title') || '').trim();
      }
      // The E-Hentai original, when the card names it (chaika's extended view: "Source URL").
      const eh = /(^|\.)(e-|ex)hentai\.org$/.test(location.hostname) ? null : card.querySelector('a[href*="hentai.org/g/"]');
      const origin = eh && /^https:\/\/(e-|ex)hentai\.org\/g\/\d+\/[0-9a-f]{10}/.test(eh.href) ? eh.href : '';
      const item = { url: g.url, title: title, pages: pageCount(card), origin: origin, card: card, titleEl: titleEl };
      if (marked[g.url]) markCard(card, titleEl, marked[g.url]);
      else ask.push(item);
    });
    if (!ask.length) return;
    askMarks(ask, null, function (v) {
      if (location.hostname !== 'panda.chaika.moe' || !v.chaika_api) return;
      chaikaOrigins(ask, function (found, report) {
        if (found.length || report.chaika_requests) askMarks(found, report);
      });
    });
  }

  // A card's page count, as the listing shows one: "24 pages", chaika's covers' "20p", a
  // "Count" in a list of details (chaika's extended view), or a table's column.
  function pageCount(card) {
    const words = card.textContent.match(/(\d+)\s*pages?\b/i);
    if (words) return parseInt(words[1], 10);
    const short = Array.prototype.find.call(card.querySelectorAll('span, div, small, li'), function (e) { return !e.children.length && /^\d+\s*p$/i.test(e.textContent.trim()); });
    if (short) return parseInt(short.textContent, 10);
    const dt = Array.prototype.find.call(card.querySelectorAll('dt'), function (e) { return /^(count|images|pages|files)$/i.test(e.textContent.trim()); });
    const dd = dt && dt.nextElementSibling;
    if (dd && /^\d+$/.test(dd.textContent.trim())) return parseInt(dd.textContent.trim(), 10);
    return tableCount(card);
  }

  // A table row's count from its column headed Images, Pages or Files (chaika's lists).
  function tableCount(card) {
    const table = card.tagName === 'TR' && card.closest('table');
    const head = table && table.querySelector('thead tr');
    if (!head) return 0;
    const at = Array.prototype.findIndex.call(head.cells, function (c) { return /^(images|pages|files)$/i.test(c.textContent.trim()); });
    const cell = at >= 0 ? card.cells[at] : null;
    return cell && /^\d+$/.test(cell.textContent.trim()) ? parseInt(cell.textContent.trim(), 10) : 0;
  }

  // panda.chaika.moe's lists don't show what an archive was kept from, but its API does
  // (the E-Hentai link, kept even when the gallery is expunged there). After PandEH's
  // first answer, the archives it doesn't know by link are asked about in one request (at
  // most 100 at a time), each answer kept in this browser, and PandEH asked again
  // with their links. Not when PandEH says chaika's day is used up (its daily limit
  // under Settings → Lookup, which these requests count toward), nor for an hour after
  // the API asks to slow down.
  const CHAIKA_KEY = 'peh-chaika-archive:';
  const CHAIKA_WAIT = 'peh-chaika-wait';
  function chaikaOrigins(ask, then) {
    const report = { chaika_requests: 0 };
    const need = [];
    const found = [];
    ask.forEach(function (item) {
      const id = (item.url.match(/\/archive\/(\d+)\//) || [])[1];
      // Known by link already, or asked about with its original already: nothing to ask.
      if (!id || item.origin || (marked[item.url] && marked[item.url].mark === 'have')) return;
      item.archive = id;
      let known = null;
      try { known = JSON.parse(localStorage.getItem(CHAIKA_KEY + id)); } catch (e) { /* none kept */ }
      if (known) fill(item, known); else need.push(item);
    });
    function fill(item, a) {
      if (!item.pages && a.pages) item.pages = a.pages;
      if (a.link) { item.origin = a.link; found.push(item); }
    }
    let waitUntil = 0;
    try { waitUntil = parseInt(localStorage.getItem(CHAIKA_WAIT), 10) || 0; } catch (e) { /* none */ }
    const batches = [];
    if (Date.now() >= waitUntil) for (let i = 0; i < need.length; i += 100) batches.push(need.slice(i, i + 100));
    let left = batches.length;
    if (!left) return then(found, report);
    batches.forEach(function (batch) {
      report.chaika_requests++;
      fetch('/api/?' + batch.map(function (i) { return 'archives=' + i.archive; }).join('&'), { credentials: 'same-origin' })
        .then(function (r) {
          if (r.status === 429 || r.status === 503) {
            report.chaika_throttled = r.status;
            try { localStorage.setItem(CHAIKA_WAIT, String(Date.now() + 3600000)); } catch (e) { /* storage full */ }
          }
          return r.ok ? r.json() : [];
        })
        .catch(function () { return []; })
        .then(function (list) {
          (Array.isArray(list) ? list : []).forEach(function (a) {
            const link = typeof a.link === 'string' && a.link.indexOf('chaika.moe') < 0 ? a.link : '';
            const known = { link: link, pages: parseInt(a.filecount, 10) || 0 };
            try { localStorage.setItem(CHAIKA_KEY + a.id, JSON.stringify(known)); } catch (e) { /* storage full: asked again next time */ }
            batch.forEach(function (item) { if (item.archive === String(a.id)) fill(item, known); });
          });
          if (--left === 0) then(found, report);
        });
    });
  }

  function askMarks(ask, extra, after) {
    const body = { galleries: ask.map(function (i) { return { url: i.url, title: i.title, pages: i.pages, origin: i.origin }; }) };
    Object.keys(extra || {}).forEach(function (k) { body[k] = extra[k]; });
    call('/api/marks', body, function (v) {
      if (!v || !v.marks) return; // PandEH not running, or marks turned off: the page as it is.
      const again = [];
      ask.forEach(function (item, i) {
        const m = v.marks[i];
        if (!m || (!m.mark && marked[item.url])) return;
        marked[item.url] = m;
        markCard(item.card, item.titleEl, m);
        // PandEH is asking Koakuma about it (one search every few seconds): asked again
        // in a while, for a few minutes at most.
        if (m.checking && (item.rounds = (item.rounds || 0) + 1) <= 40) again.push(item);
      });
      if (again.length) setTimeout(function () { askMarks(again, null, null); }, 6000);
      if (after) after(v);
    });
  }

  if (document.body) {
    let markTimer = null;
    scanListing();
    new MutationObserver(function (changes) {
      // Its own badges are no reason to look again.
      if (changes.every(function (c) { return Array.prototype.every.call(c.addedNodes, function (n) { return n.nodeType === 1 && n.classList.contains('peh-mark'); }); })) return;
      clearTimeout(markTimer);
      markTimer = setTimeout(scanListing, 400);
    }).observe(document.body, { childList: true, subtree: true });
  }

  // ---- HentaiNexus ---------------------------------------------------------------
  //
  // The gallery page (/view/<id>) lists the title, page count and tags in a table;
  // each tag is a search link that names its kind (/?q=artist:Name). They are read
  // from the page as shown, and nothing is requested from the site. Its Download
  // (/zip/<id>) stays the browser's and only tells PandEH; a second button,
  // Download with PandEH, has PandEH download it with its saved sign-in.

  if (location.hostname.replace(/^www\./, '') === 'hentainexus.com') {
    const m = location.pathname.match(/^\/view\/(\d+)/);
    const details = document.querySelector('table.view-page-details');
    if (!m || !details) return;

    function readNexus() {
      let pages = 0;
      let description = '';
      details.querySelectorAll('tr').forEach(function (tr) {
        const k = tr.querySelector('td.viewcolumn');
        const v = k && k.nextElementSibling;
        if (v && /^Pages$/i.test(k.textContent.trim())) pages = parseInt(v.textContent.replace(/,/g, ''), 10) || 0;
        if (v && /^Description$/i.test(k.textContent.trim())) description = (v.innerText || v.textContent).trim();
      });
      // <a href="/?q=tag:%22big+dick%22">: the tag's kind and name.
      const tags = [];
      details.querySelectorAll('a[href^="/?q="]').forEach(function (a) {
        const q = decodeURIComponent(a.getAttribute('href').slice(4).replace(/\+/g, ' '));
        const i = q.indexOf(':');
        if (i < 0) return;
        const t = q.slice(0, i).toLowerCase() + ':' + q.slice(i + 1).replace(/"/g, '').trim().toLowerCase();
        if (tags.indexOf(t) < 0) tags.push(t);
      });
      // Everything on the site is in English, said or not.
      if (tags.indexOf('language:english') < 0) tags.push('language:english');
      // The artist is a field of its own, not in the title: written in front as
      // "[Artist] Title", the way E-Hentai and Koakuma name galleries (as shown, not lowercased).
      const artists = [];
      details.querySelectorAll('a[href^="/?q=artist:"]').forEach(function (a) {
        const name = a.firstChild && a.firstChild.nodeType === 3 ? a.firstChild.textContent.trim() : '';
        if (name && artists.indexOf(name) < 0) artists.push(name);
      });
      let title = text('h1.title');
      if (artists.length && title.charAt(0) !== '[') title = '[' + artists.join(', ') + '] ' + title;
      const img = document.querySelector('figure.image img');
      return {
        url: location.origin + '/view/' + m[1],
        title: title,
        title_jpn: '',
        category: '',
        pages: pages,
        tags: tags,
        thumb: img ? img.src : '',
        parent: '',
        description: description,
      };
    }

    // The site places its button row over the bottom of the box (absolutely), so the
    // button joins that row as one more item, and messages go under the details table,
    // in the page's flow, where nothing covers them.
    const download = document.querySelector('a[href^="/zip/"]');
    const send = document.createElement('a');
    send.className = 'button is-primary';
    send.style.marginRight = '1em';
    send.textContent = 'Send to PandEH';
    const status = document.createElement('div');
    status.style.cssText = 'margin-top:1em;font-size:14px;line-height:1.4;opacity:0.85';
    send.addEventListener('click', function (e) {
      e.preventDefault();
      sendAndPick(readNexus(), status);
    });
    details.parentNode.insertBefore(status, details.nextSibling);
    const row = document.querySelector('nav.depict-button-set .level-left');
    if (row) {
      const item = document.createElement('div');
      item.className = 'level-item';
      item.appendChild(send);
      row.appendChild(item);
      // Four buttons may not fit a narrow window on one line.
      row.style.flexWrap = 'wrap';
      row.style.rowGap = '0.5em';
    } else {
      // A changed page: the button just under the table, above the messages.
      details.parentNode.insertBefore(send, status);
    }

    // The site's Download stays the browser's: clicking it only tells PandEH, so
    // the .zip links up when a scan finds it. "Download with PandEH" is the
    // other way: PandEH downloads it, with the sign-in saved in its settings.
    if (download) {
      download.addEventListener('click', function () {
        call('/api/gallery', { gallery: readNexus() }, function (v, err) {
          status.textContent = err ? err : (v.status === 'waiting' ? 'PandEH will link this download when it arrives.' : sentText(v));
        });
      });
      const fetchIt = document.createElement('a');
      fetchIt.className = 'button is-primary';
      fetchIt.style.marginRight = '1em';
      fetchIt.textContent = 'Download with PandEH';
      fetchIt.addEventListener('click', function (ev) {
        ev.preventDefault();
        status.style.fontWeight = 'bold';
        status.textContent = 'Sending to PandEH…';
        call('/api/download', { archive_url: location.origin + '/zip/' + m[1], gallery: readNexus() }, function (v, err) {
          // Not taken: nothing else happens; the site's Download is still there.
          if (err) return (status.textContent = 'PandEH did not take it: ' + err + '. The site\x27s Download still works as usual.');
          if (v.status === 'held') {
            status.textContent = v.note + '. Held in PandEH\x27s Downloads: choose "Download anyway" there to download it again.';
          } else {
            status.textContent = 'Downloading in PandEH: ' + v.name + (v.note ? ' (' + v.note + ')' : '') + '.';
          }
        });
      });
      if (row) {
        const item = document.createElement('div');
        item.className = 'level-item';
        item.appendChild(fetchIt);
        row.appendChild(item);
      } else {
        details.parentNode.insertBefore(fetchIt, status);
      }
    }
    // Is it in the library already? Nothing is said when PandEH is not running.
    askStatus(readNexus(), function (v, err) {
      if (err || !v || !v.known) {
        if (staleNote(v)) { status.textContent = staleNote(v).trim(); linkStale(status, v); }
        return;
      }
      status.textContent = v.text + '.' + staleNote(v); linkStale(status, v);
      status.style.fontWeight = 'bold';
      openOnClick(status, v);
    });
    return;
  }

  // ---- panda.chaika.moe's lists: Download with PandEH on each archive ------------
  //
  // The extended and cover views have the site's Download on each archive; a PandEH
  // one goes beside it, and in the extended view Send to PandEH too (as on the
  // archive page: links it to a gallery you have, by its E-Hentai Source URL as well, so an
  // expunged one is found). On a click (only then), the archive's details come from
  // chaika's API (/api/?archive=<n>: its gallery, titles, tags, count and size), as its
  // page would give them; without them a download still goes ahead.
  function chaikaListDownloads() {
    document.querySelectorAll('.dm-ext-actions a[href$="/download/"], .as-card-meta a[href$="/download/"]').forEach(function (dl) {
      const id = (dl.getAttribute('href').match(/^\/archive\/(\d+)\/download\/$/) || [])[1];
      if (!id || dl.dataset.peh) return;
      dl.dataset.peh = '1';
      const card = dl.closest('.dm-ext-row, .as-card');
      const extended = !!dl.closest('.dm-ext-actions');
      function link(label, cls) {
        const x = document.createElement('a');
        x.href = '#';
        x.textContent = label;
        if (cls) x.className = cls;
        return x;
      }
      const b = link(extended ? 'Download with PandEH' : 'PandEH', extended ? 'btn btn-sm btn-outline-info' : '');
      b.title = 'Download with PandEH';
      let send = null;
      if (extended) {
        send = link('Send to PandEH', 'btn btn-sm btn-outline-info');
        dl.parentNode.insertBefore(send, dl.nextSibling);
        dl.parentNode.insertBefore(b, send);
      } else {
        const span = document.createElement('span');
        span.appendChild(b);
        const holder = dl.closest('span') || dl;
        holder.parentNode.insertBefore(span, holder.nextSibling);
      }
      // What PandEH says: under the extended view's buttons, in the corner for covers.
      let line = null;
      function statusLine() {
        if (!line) {
          line = document.createElement('div');
          line.style.cssText = 'font-size:13px;opacity:.85;margin:4px 0';
          line.dataset.prefix = 'PandEH: ';
          b.parentNode.parentNode.insertBefore(line, b.parentNode.nextSibling);
        }
        return line;
      }
      function say(t) {
        if (!extended) { toast(t); return; }
        statusLine().textContent = 'PandEH: ' + t;
      }
      const shownTitle = (((card && card.querySelector('.dm-ext-title a, .as-card-title')) || {}).textContent || '').trim();
      // The E-Hentai original the card names (the extended view's Source URL), else one kept
      // from an earlier look-up of this archive.
      function originOf() {
        const src = card && card.querySelector('a[href*="hentai.org/g/"]');
        if (src) return src.href;
        let known = null;
        try { known = JSON.parse(localStorage.getItem(CHAIKA_KEY + id)); } catch (e) { /* none kept */ }
        return known && known.link ? known.link : '';
      }
      // The archive's gallery as its page would give it, from chaika's API; null without one.
      function details(then) {
        say('asking chaika for the archive\x27s details…');
        const img = card && card.querySelector('img');
        fetch('/api/?archive=' + id, { credentials: 'same-origin' })
          .then(function (r) { return r.ok ? r.json() : null; })
          .catch(function () { return null; })
          .then(function (a) {
            if (!a || !a.gallery) return then(null, a);
            then({
              url: location.origin + '/gallery/' + a.gallery + '/',
              title: a.title || shownTitle,
              title_jpn: a.title_jpn || '',
              category: a.category || '',
              pages: parseInt(a.filecount, 10) || 0,
              tags: (Array.isArray(a.tags) ? a.tags : []).map(function (t) { return String(t).replace(/_/g, ' '); }),
              thumb: img ? img.src : '',
              parent: '',
              description: '',
              rating: a.rating > 0 ? a.rating : null,
              size: a.filesize || null,
              origin: originOf(),
            }, a);
          });
      }
      if (send) {
        send.addEventListener('click', function (ev) {
          ev.preventDefault();
          if (send.dataset.busy) return;
          send.dataset.busy = '1';
          details(function (gallery) {
            delete send.dataset.busy;
            if (!gallery) return say('chaika did not say which gallery this archive is, so there is nothing to send.');
            sendAndPick(gallery, statusLine());
          });
        });
      }
      b.addEventListener('click', function (ev) {
        ev.preventDefault();
        if (b.dataset.busy) return;
        b.dataset.busy = '1';
        details(function (gallery, a) {
          say('sending to PandEH…');
          call('/api/download', { archive_url: location.origin + '/archive/' + id + '/download/', gallery: gallery, name: (a && a.title) || shownTitle }, function (v, err) {
            delete b.dataset.busy;
            if (err) return say('not taken: ' + err + '. The site\x27s Download still works as usual.');
            say(v.status === 'held'
              ? v.note + '. Held in PandEH\x27s Downloads: choose "Download anyway" there to download it again.'
              : 'downloading: ' + v.name + (v.note ? ' (' + v.note + ')' : ''));
          });
        });
      });
    });
  }

  // ---- panda.chaika.moe ------------------------------------------------------------
  //
  // An archive page (/archive/<n>/) and a gallery page (/gallery/<n>/) have the title
  // and the Japanese one in their header (h2.dt-title, .dt-subtitle), the counts and
  // links in key/value lists (<li><span class="dm-kv-key">Images</span><span
  // class="dm-kv-val">18</span></li>), and the tags as links (/tag/female:big_breasts/,
  // on gallery pages /gallery-tag/…). They are read from the page as shown; nothing is
  // requested from the site. Galleries are known by their gallery page, and by the
  // E-Hentai original it names. On an archive page, Download with PandEH has
  // PandEH fetch the archive (no sign-in needed; two at a time).

  if (location.hostname === 'panda.chaika.moe') {
    chaikaListDownloads();
    const kind = (location.pathname.match(/^\/(archive|gallery)\/(\d+)/) || []);
    const header = document.querySelector('.dt-header');
    if (!kind[1] || !header) return;

    // Reasons that aren't a publisher.
    const NOT_PUBLISHERS = ['backup', 'user', 'unknown', 'other', 'none'];

    // A list item's value by its key, in either page's wording ("Images" / "Files").
    function kv(names) {
      const key = Array.prototype.find.call(document.querySelectorAll('ul.dm-kv .dm-kv-key'), function (k) { return names.indexOf(k.textContent.trim()) >= 0; });
      return key ? key.parentNode.querySelector('.dm-kv-val') : null;
    }
    // Its text; "None" (shown greyed) when it has none.
    function kvText(names) {
      const v = kv(names);
      return v && !v.querySelector('.dm-muted, .dm-dim') ? v.textContent.trim() : '';
    }
    let galleryId = kind[1] === 'gallery' ? kind[2] : null;
    if (!galleryId) {
      const linked = kv(['Linked gallery']);
      const href = linked ? (linked.getAttribute('href') || (linked.querySelector('a') || {}).href || '') : '';
      galleryId = (href.match(/\/gallery\/(\d+)/) || [])[1] || null;
    }
    const originVal = kv(['Source link', 'Source URL']);
    const originLink = originVal && originVal.querySelector('a[href*="hentai.org/g/"]');
    const origin = originLink ? originLink.href : '';

    function readChaika() {
      if (!galleryId) return null;
      const tags = [];
      document.querySelectorAll('.dt-tags a[href^="/tag/"], .dt-tags a[href^="/gallery-tag/"]').forEach(function (a) {
        const t = decodeURIComponent(a.getAttribute('href').replace(/^\/(gallery-)?tag\//, '').replace(/\/$/, '')).replace(/_/g, ' ');
        if (t && tags.indexOf(t) < 0) tags.push(t);
      });
      // An archive's Reason is mostly the publisher it was kept from (irodori, wanimagazine,
      // enshodo …): a publisher tag, as HentaiNexus gives one. "backup" and the like say
      // why it was kept, not who published it.
      const reason = kvText(['Reason']).toLowerCase();
      if (reason && NOT_PUBLISHERS.indexOf(reason) < 0 && tags.indexOf('publisher:' + reason) < 0) tags.push('publisher:' + reason);
      // "51.4 MB<small>53903117 bytes</small>": the exact bytes, under the rounded size.
      const sizeVal = kv(['Total image size', 'Unpacked size', 'Unpacked file size']);
      const small = sizeVal && sizeVal.querySelector('small');
      const bytes = small ? (small.textContent.replace(/[,\s]/g, '').match(/^(\d+)/) || [])[1] : null;
      const rating = parseFloat(kvText(['Rating']));
      const title = header.querySelector('.dt-title');
      const jpn = header.querySelector('.dt-subtitle');
      const cover = document.querySelector('#inline-cover-container img');
      return {
        url: location.origin + '/gallery/' + galleryId + '/',
        title: title ? (title.getAttribute('title') || shown(title)).trim() : '',
        title_jpn: jpn ? (jpn.getAttribute('title') || shown(jpn)).trim() : '',
        category: kvText(['Category']),
        pages: parseInt(kvText(['Images', 'Files', 'File count']), 10) || 0,
        tags: tags,
        thumb: cover ? (cover.getAttribute('data-image-url') || cover.src) : '',
        parent: '',
        description: '',
        rating: rating > 0 ? rating : null,
        size: bytes ? parseInt(bytes, 10) : null,
        origin: origin,
      };
    }

    // The header (title and Download) has a fixed height, so the buttons join it beside
    // the site's Download, and what PandEH says goes on a line of its own under it.
    const download = kind[1] === 'archive' ? header.querySelector('a[href="/archive/' + kind[2] + '/download/"]') : null;
    const row = document.createElement('div');
    row.style.cssText = 'display:flex;gap:6px;align-items:center;flex-wrap:wrap;margin-left:8px';
    const group = header.querySelector('.dt-download');
    if (group) group.parentNode.insertBefore(row, group.nextSibling); else header.appendChild(row);
    const status = document.createElement('div');
    status.dataset.prefix = 'PandEH Status: ';
    status.style.cssText = 'margin:4px 0 10px;font-size:14px;opacity:0.85';
    header.parentNode.insertBefore(status, header.nextSibling);
    function say(msg) { status.textContent = status.dataset.prefix + msg; }
    function button(label) {
      const a = document.createElement('a');
      a.className = 'btn dt-btn';
      a.href = '#';
      a.textContent = label;
      row.appendChild(a);
      return a;
    }
    if (galleryId) {
      button('Send to PandEH').addEventListener('click', function (ev) {
        ev.preventDefault();
        sendAndPick(readChaika(), status);
      });
    }
    if (download) {
      button('Download with PandEH').addEventListener('click', function (ev) {
        ev.preventDefault();
        say('Sending to PandEH…');
        call('/api/download', { archive_url: location.origin + download.getAttribute('href'), gallery: readChaika() }, function (v, err) {
          if (err) return say('PandEH did not take it: ' + err + '. The site\x27s Download still works as usual.');
          say(v.status === 'held'
            ? v.note + '. Held in PandEH\x27s Downloads: choose "Download anyway" there to download it again.'
            : 'Downloading in PandEH: ' + v.name + (v.note ? ' (' + v.note + ')' : ''));
        });
      });
    }
    // Is it in the library already (by this gallery page, or by the E-Hentai original)?
    say('checking…');
    const name = header.querySelector('.dt-title');
    askStatus(readChaika() || { url: origin, origin: origin, title: name ? (name.getAttribute('title') || shown(name)).trim() : '' }, function (v, err) {
      if (err) return say(err);
      say((v && v.known ? v.text + '.' : 'Ready' + (staleNote(v) ? '.' : '')) + staleNote(v)); linkStale(status, v);
      openOnClick(status, v);
    });
    return;
  }

  // ---- Koakuma ----------------------------------------------------------------
  //
  // The gallery page (/g/<id>/<key>, or /g/<id>) shows the title, page count and tags;
  // they are read from the page as shown. The gallery is also read from the
  // site's own API (/api/v1/galleries/<id>), from this page and with your sign-in, as
  // the site itself does: its title, page count, category, language and the tags it
  // gives, added to what the page shows. The site's own Download is left to do its own
  // thing (its checks run in the browser as usual): clicking it only tells PandEH,
  // so the file links up when a scan finds it. The site changes pages without
  // reloading, so the page is watched.

  if (KOAKUMA.indexOf(location.hostname.replace(/^www\./, '')) >= 0) {
    const GALLERY = /^\/g\/(\d+)(?:\/([0-9a-f]+))?(?:[\/?#]|$)/;
    // What the API said about the gallery on this page: { id, g, ready } (g null while asking or
    // when it can't; ready is done once it answered, failed, or took too long to wait for).
    let api = { id: null, g: null, ready: Promise.resolve() };
    function readApi(id) {
      if (api.id === id) return;
      api = { id: id, g: null, ready: null };
      const asked = fetch('/api/v1/galleries/' + id, { credentials: 'same-origin', headers: { Accept: 'application/vnd.api+json' } })
        .then(function (r) { return r.ok ? r.json() : null; })
        .then(function (doc) {
          if (!doc || !doc.data || api.id !== id) return;
          const a = doc.data.attributes || {};
          const tags = [];
          const links = (doc.data.relationships && doc.data.relationships.tags && doc.data.relationships.tags.data) || [];
          links.forEach(function (l) {
            const t = (doc.included || []).find(function (x) { return x.type === 'tags' && x.id === l.id; });
            if (!t || !t.attributes) return;
            const ns = (t.attributes.namespace || '').toLowerCase();
            tags.push((ns ? ns + ':' : '') + String(t.attributes.name || '').toLowerCase());
          });
          if (a.language && a.language.name) tags.push('language:' + a.language.name.toLowerCase());
          const cover = a.cover && a.cover.url ? (a.cover.url.charAt(0) === '/' ? location.origin + a.cover.url : a.cover.url) : '';
          // The version before this one, and the newest: PandEH then knows which copy this replaces.
          const version = function (rel) {
            const r = (doc.data.relationships || {})[rel];
            const n = r && r.data && String(r.data.id);
            return n && /^\d+$/.test(n) && n !== id ? location.origin + '/g/' + n : '';
          };
          api.g = {
            title: a.title || '', pages: a.pages || 0, category: (a.category && a.category.name) || '', tags: tags, thumb: cover,
            parent: version('previous_version'), newest: version('newer_version'),
          };
          build();
        })
        .catch(function () { /* the page alone will do */ });
      api.ready = Promise.race([asked, new Promise(function (done) { setTimeout(done, 8000); })]);
    }

    function galleryHeader() {
      if (!GALLERY.test(location.pathname)) return null;
      const h1 = document.querySelector('h1');
      return h1 ? (h1.closest('header') || h1.parentNode) : null;
    }

    function readGallery() {
      const m = location.pathname.match(GALLERY);
      const head = galleryHeader();
      if (!m) return null;
      if (!head) return api.id === m[1] && api.g ? fromApi(m, null) : null;
      return fromApi(m, readKoakuma(m, head));
    }

    // The page's reading, filled in and added to from the API's.
    function fromApi(m, g) {
      const a = api.id === m[1] ? api.g : null;
      if (!g) {
        if (!a) return null;
        g = { url: location.origin + '/g/' + m[1] + (m[2] ? '/' + m[2] : ''), title: '', title_jpn: '', category: '', pages: 0, tags: [], thumb: '', parent: '', newer: [], description: '' };
      }
      if (a) {
        g.title = g.title || a.title;
        g.pages = g.pages || a.pages;
        g.category = g.category || a.category;
        g.thumb = g.thumb || a.thumb;
        a.tags.forEach(function (t) { if (g.tags.indexOf(t) < 0) g.tags.push(t); });
        g.parent = g.parent || a.parent;
        if (a.newest && g.newer.indexOf(a.newest) < 0) g.newer.push(a.newest);
      }
      return g;
    }

    // Koakuma's gallery page: the tags in #gallery-tags, each a link titled with its full
    // name (<a href="/tags/212185" title="artist:hoshizora">), the category a link to
    // /categories/<slug>, "71 pages, 124.6 MiB", the rating ("4.9 · 4 ratings") and the
    // uploader under the cover.
    function readKoakuma(m, head) {
      const box = document.getElementById('gallery-tags');
      const tags = [];
      if (box) box.querySelectorAll('a[title*=":"]').forEach(function (a) {
        const t = a.getAttribute('title').trim().toLowerCase();
        if (t && tags.indexOf(t) < 0) tags.push(t);
      });
      let pages = 0;
      let size = null;
      head.querySelectorAll('span').forEach(function (s) {
        const n = s.textContent.trim().match(/^(\d+)\s+pages?(?:,\s*([\d.]+)\s*(KiB|MiB|GiB|KB|MB|GB))?$/i);
        if (!n || pages) return;
        pages = parseInt(n[1], 10);
        if (n[2]) size = Math.round(parseFloat(n[2]) * Math.pow(1024, { k: 1, m: 2, g: 3 }[n[3][0].toLowerCase()]));
      });
      let uploader = '';
      let rating = null;
      head.querySelectorAll('dt').forEach(function (dt) {
        const dd = dt.nextElementSibling;
        if (!dd) return;
        if (/^\s*Uploader\s*$/i.test(dt.textContent)) uploader = dd.textContent.trim();
        if (/^\s*Rating\s*$/i.test(dt.textContent)) {
          const r = parseFloat(dd.textContent);
          if (r > 0 && r <= 5) rating = r;
        }
      });
      if (uploader && tags.indexOf('uploader:' + uploader.toLowerCase()) < 0) tags.push('uploader:' + uploader);
      const links = koakumaLinks(box);
      links.publishers.forEach(function (p) { if (tags.indexOf(p) < 0) tags.push(p); });
      const cat = head.querySelector('a[href*="/categories/"]');
      // The cover, its largest size (the last in its srcset).
      const img = head.querySelector('figure img');
      let thumb = '';
      if (img) {
        const set = (img.getAttribute('srcset') || '').split(',').map(function (x) { return x.trim().split(/\s+/)[0]; }).filter(Boolean);
        thumb = set.length ? set[set.length - 1] : img.src;
      }
      const newer = [];
      document.querySelectorAll('#refs a[href*="/g/"]').forEach(function (a) {
        if (newer.indexOf(a.href) < 0) newer.push(a.href);
      });
      return {
        url: location.origin + '/g/' + m[1] + (m[2] ? '/' + m[2] : ''),
        title: shown(document.getElementById('gallery-title') || head.querySelector('h1')).trim(),
        title_jpn: '',
        category: cat ? cat.textContent.trim() : '',
        pages: pages,
        tags: tags,
        thumb: thumb,
        parent: '',
        newer: newer,
        description: '',
        rating: rating,
        size: size,
        origin: links.origin,
      };
    }

    // The gallery's sources: under the tags, a "links" row links to where it came from
    // (<dt data-links>links</dt><dd><ul aria-label="Links"><li><a href="https://…">
    // <span>Name</span></a>). An E-Hentai or ExHentai gallery is its original, sent as
    // chaika's Source link is (PandEH links it and reads E-Hentai's metadata). A
    // publisher's store is named as the link shows it: a publisher tag, as HentaiNexus and
    // chaika give one. Links to an artist's own pages are neither.
    const NOT_PUBLISHER_HOSTS = ['twitter.com', 'x.com', 'pixiv.net', 'fanbox.cc', 'patreon.com', 'fantia.jp', 'skeb.jp', 'ci-en.net', 'ci-en.dlsite.com', 'bsky.app', 'instagram.com', 'youtube.com', 'e-hentai.org', 'exhentai.org'];
    const EH_GALLERY = /^https:\/\/(e-|ex)hentai\.org\/g\/\d+\/[0-9a-f]{10}/;
    function koakumaLinks(box) {
      const out = { publishers: [], origin: '' };
      (box || document).querySelectorAll('dt').forEach(function (dt) {
        if (!dt.hasAttribute('data-links') && !/^\s*links?\s*$/i.test(dt.textContent)) return;
        const dd = dt.nextElementSibling;
        if (!dd) return;
        dd.querySelectorAll('a[href^="http"]').forEach(function (a) {
          if (EH_GALLERY.test(a.href)) {
            if (!out.origin) out.origin = a.href;
            return;
          }
          let host = '';
          try { host = new URL(a.href).hostname.replace(/^www\./, ''); } catch (e) { return; }
          if (NOT_PUBLISHER_HOSTS.some(function (h) { return host === h || host.endsWith('.' + h); })) return;
          const name = (a.querySelector('span') || a).textContent.replace(/\s+/g, ' ').trim().toLowerCase();
          if (name && out.publishers.indexOf('publisher:' + name) < 0) out.publishers.push('publisher:' + name);
        });
      });
      return out;
    }

    function isDownload(b) {
      return b && /^\s*download\b/i.test(b.textContent);
    }

    // Koakuma's torrents: "Send torrent to PandEH" beside Download torrent, on a gallery's
    // Torrents tab (in each torrent's menu) and on a torrent's own page (/torrents/<id>).
    function koakumaTorrents() {
      document.querySelectorAll('a[href*="/torrents/"][href$="/download"]').forEach(function (a) {
        if (a.dataset.pehTorrent) return;
        a.dataset.pehTorrent = '1';
        const what = function () {
          let id = (location.pathname.match(/^\/g\/(\d+)/) || [])[1];
          if (!id) {
            const t = document.getElementById('torrent-title');
            const link = t && t.parentNode.querySelector('a[href*="/g/"]');
            id = link && ((link.getAttribute('href') || '').match(/\/g\/(\d+)/) || [])[1];
          }
          if (!id) return null;
          // The gallery's page data, on its own tabs: its tags come with the link.
          let g = null;
          if (/^\/g\//.test(location.pathname)) {
            try { g = readGallery(); } catch (e) { /* the link alone will do */ }
          }
          return { gallery_url: location.origin + '/g/' + id, gallery: g, outdated: false };
        };
        if (a.getAttribute('role') === 'menuitem') {
          torrentButton(a, a.href, what, { className: a.className, inMenu: true });
        } else {
          const box = a.parentNode && /\bgrid\b/.test(a.parentNode.className) ? a.parentNode : a;
          torrentButton(box, a.href, what, { className: a.className });
        }
      });
    }

    let builtFor = ''; // the page the panel was built for
    let panel = null;
    let status = null;
    let startList = null; // what the panel's Download with PandEH does
    function build() {
      const m = location.pathname.match(GALLERY);
      if (m) readApi(m[1]);
      const head = galleryHeader();
      if (!head) { builtFor = ''; return; }
      if (builtFor === location.pathname && panel && document.contains(panel)) return;
      const download = Array.prototype.find.call(head.querySelectorAll('button, a'), isDownload);
      // Not drawn yet; once the API has answered, the panel goes under the title instead.
      if (!download && !api.g) return;
      builtFor = location.pathname;
      if (panel) panel.remove();
      panel = document.createElement('div');
      panel.style.cssText = 'margin:6px 0 10px;font-size:13px;line-height:1.4';
      const send = document.createElement('button');
      send.type = 'button';
      send.className = download ? download.className : '';
      send.textContent = 'Send to PandEH';
      status = document.createElement('div');
      status.style.cssText = 'margin-top:6px;opacity:0.85';
      // The page read for a button: what went wrong said in the status line, never nothing.
      function readForClick() {
        try {
          const g = readGallery();
          if (!g) status.textContent = 'Could not read this gallery page (not drawn yet?): try again in a moment.';
          return g;
        } catch (e) {
          status.textContent = 'Could not read this gallery page: ' + e.message + '. The site\x27s Download still works as usual.';
          return null;
        }
      }
      send.addEventListener('click', function () {
        const g = readForClick();
        if (g) sendAndPick(g, status);
      });
      panel.appendChild(send);
      // Koakuma's download page lists every picture (#download-data: each page's link and
      // size), which its Download then fetches and packs in the browser. "Download with
      // PandEH" sends that list instead, and PandEH fetches and packs them.
      const gid = (location.pathname.match(GALLERY) || [])[1];
      startList = null;
      if (gid) {
        const fetchIt = document.createElement('button');
        fetchIt.type = 'button';
        fetchIt.className = send.className;
        fetchIt.style.marginLeft = '6px';
        fetchIt.textContent = 'Download with PandEH';
        startList = function () {
          status.textContent = 'Reading the download list…';
          // With the version before this one, so that PandEH takes the pages it has from there.
          api.ready.then(function () { if (api.id === gid) fetchList(); });
        };
        fetchIt.addEventListener('click', startList);
        const fetchList = function () {
          const g = readForClick();
          if (!g) return;
          const pageUrl = '/g/' + gid + '/download';
          fetch(pageUrl, { credentials: 'same-origin' })
            .then(function (r) {
              if (r.ok) return r.text();
              // Cloudflare's check ("Just a moment…") answers a script's request with 403 (or
              // 503): it can only be passed in the browser, on the page itself.
              return r.text().catch(function () { return ''; }).then(function (body) {
                const check = r.headers.get('cf-mitigated') === 'challenge' || /challenge-platform|cf-chl|cf_chl|Just a moment/i.test(body);
                const e = new Error('the site answered ' + r.status);
                e.check = check || r.status === 403;
                throw e;
              });
            })
            .then(function (html) {
              const doc = new DOMParser().parseFromString(html, 'text/html');
              const el = doc.getElementById('download-data');
              if (!el) throw new Error('its download page has no list of pictures (it may want you to open it first)');
              const manifest = JSON.parse(el.textContent);
              const pages = (manifest.pages || []).map(function (p) {
                const o = p.original || {};
                return { n: p.n, url: o.url ? new URL(o.url, location.href).href : '', size: o.size || 0, ext: o.ext || '' };
              }).filter(function (p) { return p.url; });
              if (!pages.length) throw new Error('its download list is empty');
              status.textContent = 'Sending to PandEH…';
              call('/api/download', { images: true, gallery: g, pages: pages }, function (v, err) {
                if (err) return (status.textContent = 'PandEH did not take it: ' + err + '. The site\x27s Download still works as usual.');
                status.textContent = v.status === 'held'
                  ? v.note + '. Held in PandEH\x27s Downloads: choose "Download anyway" there to download it again.'
                  : 'Downloading in PandEH: ' + v.name + ' (' + pages.length + ' pictures).';
              });
            })
            .catch(function (e) {
              if (!e.check) return (status.textContent = 'Could not read the download list: ' + e.message + '. The site\x27s Download still works as usual.');
              // Most likely Cloudflare's check: passed once in the browser, the script gets through.
              status.textContent = 'Koakuma wants a quick browser check first (Cloudflare; ' + e.message + '). ';
              const open = document.createElement('a');
              open.href = pageUrl;
              open.target = '_blank';
              open.rel = 'noopener';
              open.textContent = 'Open the download page';
              open.style.textDecoration = 'underline';
              status.appendChild(open);
              status.appendChild(document.createTextNode(', pass the check there (or use the site\x27s Download once), then click Download with PandEH again.'));
            });
        };
        panel.appendChild(fetchIt);
        // Its torrents, from the gallery page itself: the Torrents tab's count says whether it
        // has any; clicked, the tab is read in the background and its torrent sent (several:
        // listed below to pick from).
        const tab = document.querySelector('a[href$="/g/' + gid + '/torrents"]');
        const count = tab && tab.querySelector('[data-tab-count-value]');
        const torrents = count ? parseInt(count.textContent, 10) || 0 : -1;
        if (torrents !== 0 && !/\/torrents\/?$/.test(location.pathname)) {
          const tb = document.createElement('button');
          tb.type = 'button';
          tb.className = send.className;
          tb.style.marginLeft = '6px';
          tb.textContent = torrents > 1 ? 'Send torrent to PandEH (' + torrents + ')' : 'Send torrent to PandEH';
          tb.title = 'Hand this gallery\x27s torrent to your torrent client through PandEH, and link its download to this gallery';
          tb.addEventListener('click', function () {
            const g = readForClick();
            const p = function () { return { gallery_url: location.origin + '/g/' + gid, gallery: g, outdated: false }; };
            const say = function (t) { status.textContent = t; };
            tb.disabled = true;
            say('Reading the gallery\x27s torrents…');
            fetch('/g/' + gid + '/torrents', { credentials: 'same-origin' })
              .then(function (r) { if (!r.ok) throw new Error('the site answered ' + r.status); return r.text(); })
              .then(function (html) {
                const doc = new DOMParser().parseFromString(html, 'text/html');
                const found = [];
                doc.querySelectorAll('a[href*="/torrents/"][href$="/download"]').forEach(function (a) {
                  const url = new URL(a.getAttribute('href'), location.href).href;
                  if (found.some(function (f) { return f.url === url; })) return;
                  // Its name: the menu's "More actions for <name>", or the torrent's own link.
                  const uuid = (url.match(/\/torrents\/([^/]+)\/download/) || [])[1];
                  const trigger = uuid && doc.getElementById('torrent-' + uuid + '-menu-trigger');
                  const own = uuid && doc.querySelector('a[href$="/torrents/' + uuid + '"]');
                  const name = (trigger && (trigger.getAttribute('aria-label') || '').replace(/^More actions for /, '')) || (own && own.textContent.trim()) || 'torrent';
                  found.push({ url: url, name: name });
                });
                if (!found.length) { tb.disabled = false; return say('This gallery has no torrents (or its Torrents tab could not be read).'); }
                if (found.length === 1) return sendTorrent(found[0].url, p(), say, function () { tb.disabled = false; });
                tb.disabled = false;
                say('Which torrent? ');
                found.forEach(function (f) {
                  const pick = document.createElement('button');
                  pick.type = 'button';
                  pick.textContent = f.name;
                  pick.style.cssText = 'display:block;margin:4px 0;cursor:pointer;text-align:left';
                  pick.addEventListener('click', function () { sendTorrent(f.url, p(), say, function () {}); });
                  status.appendChild(pick);
                });
              })
              .catch(function (e) { tb.disabled = false; say('Could not read the gallery\x27s torrents: ' + e.message + '. Its Torrents tab has them too.'); });
          });
          panel.appendChild(tb);
        }
      }
      panel.appendChild(status);
      const actions = download ? download.parentNode : head.querySelector('h1');
      actions.parentNode.insertBefore(panel, actions.nextSibling);
      // Is it in the library already (by its link, or its E-Hentai original in the links
      // row)? Nothing is said when PandEH is not running.
      const said = status;
      api.ready.then(function () {
        if (status !== said || api.id !== gid) return; // another gallery's page by now
        let g = null;
        try { g = readGallery(); } catch (e) { /* said when a button is clicked */ }
        if (!g) return;
        askStatus(g, function (v, err) {
          // Said once only, so started even if the site drew the page again meanwhile.
          if (v && v.download && api.id === gid && startList) startNewest(g, v);
          if (status !== said) return;
          if (err || !v || !v.known) {
            if (staleNote(v)) { status.textContent = staleNote(v).trim(); linkStale(status, v); }
            return;
          }
          if (!v.download) status.textContent = v.text + '.' + staleNote(v);
          linkStale(status, v);
          status.style.fontWeight = 'bold';
          openOnClick(status, v);
          // The cover gets the listing's border: in the library, likely so, or an older version is.
          const st = MARK_STYLE[v.known === 'older' ? 'newer' : v.known];
          const cover = head.querySelector('figure img');
          const frame = cover && (cover.closest('figure') || cover);
          if (frame && st) {
            frame.style.outline = '3px ' + st.outline + ' ' + st.color;
            frame.style.outlineOffset = '-3px';
            frame.title = v.text;
          }
        });
      });
    }

    // Opened by Download the newest version in PandEH (which says so once, just after that
    // click): starts Download with PandEH by itself. A newer one still, uploaded since PandEH
    // last looked, is opened instead.
    function startNewest(g, v) {
      const number = function (url) { return parseInt((url.match(/\/g\/(\d+)/) || [])[1], 10) || 0; };
      const newest = g.newer.reduce(function (a, b) { return number(b) > number(a) ? b : a; }, g.url);
      if (number(newest) <= number(g.url)) return startList();
      call('/api/newest', { url: g.url, newest: newest }, function (r, err) {
        if (err) return (status.textContent = v.text + '. The site has a newer one still, listed on this page.');
        location.href = newest;
      });
    }

    // The site's Download: tell PandEH, and let the site carry on.
    document.addEventListener('click', function (ev) {
      const b = ev.target.closest && ev.target.closest('button, a');
      if (!isDownload(b) || (panel && panel.contains(b)) || !galleryHeader() || !galleryHeader().contains(b)) return;
      const g = readGallery();
      if (!g) return;
      call('/api/gallery', { gallery: g }, function (v, err) {
        if (!status) return;
        status.textContent = err ? err : (v.status === 'waiting' ? 'PandEH will link this download when it arrives.' : sentText(v));
      });
    }, true);

    let queued = false;
    new MutationObserver(function () {
      if (queued) return;
      queued = true;
      setTimeout(function () { queued = false; build(); koakumaTorrents(); }, 300);
    }).observe(document.body, { childList: true, subtree: true });
    build();
    koakumaTorrents();
    return;
  }

  // ---- The favorites list: its notes to PandEH --------------------------------
  //
  // favorites.php shows each gallery's note under it (<div class="glfnote" id="favnote_
  // 4326555">Note: …</div>, in every display mode). Opening the page sends its galleries (each a
  // favorite, which tells PandEH which search results are) and the notes on them
  // to PandEH, which fills them into galleries with no comment yet (yours there are
  // never replaced) and keeps those for galleries not downloaded yet. Nothing is asked of
  // the site; nothing is shown.

  // ---- My Tags: its tagsets to PandEH's Tag highlights ----------------------------
  //
  // Export reads the shown tagset (or every one, a page each) again from the site, as saved
  // there, and hands the pages to PandEH, which asks before replacing anything.
  if (/^\/mytags\/?$/.test(location.pathname)) {
    const list = document.getElementById('usertags_outer');
    if (!list) return;
    const menu = document.querySelector('select[onchange*="change_tagset"]');
    const sets = menu ? Array.prototype.map.call(menu.options, function (o) { return o.value; }) : [];
    const bar = document.createElement('div');
    bar.style.cssText = 'clear:both;margin:8px 0;text-align:center';
    const said = document.createElement('span');
    said.style.marginLeft = '8px';
    const buttons = [];
    const add = function (label, tip, which) {
      const b = document.createElement('button');
      b.type = 'button';
      b.textContent = label;
      b.title = tip;
      b.style.cssText = 'margin:0 4px;cursor:pointer';
      b.addEventListener('click', function () { run(which()); });
      bar.appendChild(b);
      buttons.push(b);
    };
    const run = function (which) {
      const pages = [];
      const end = function (text) {
        said.textContent = text;
        buttons.forEach(function (b) { b.disabled = false; });
      };
      buttons.forEach(function (b) { b.disabled = true; });
      const next = function () {
        if (pages.length === which.length) {
          said.textContent = 'Sending to PandEH…';
          call('/api/mytags', { pages: pages }, function (v, err) {
            end(err ? 'PandEH did not take it: ' + err + '.' : 'Sent ' + v.tags + ' tags: confirm the import in PandEH\x27s Tag highlights.');
          });
          return;
        }
        said.textContent = 'Reading ' + (which.length > 1 ? 'tagset ' + (pages.length + 1) + ' of ' + which.length : 'the tagset') + '…';
        const n = which[pages.length];
        fetch('/mytags' + (n ? '?tagset=' + encodeURIComponent(n) : ''), { credentials: 'same-origin' })
          .then(function (r) { if (!r.ok) throw new Error('the site answered ' + r.status); return r.text(); })
          .then(function (html) {
            pages.push(html);
            // Unhurried between tagsets, as the site asks of scripts.
            setTimeout(next, pages.length < which.length ? 3000 : 0);
          })
          .catch(function (e) { end('Could not read My Tags: ' + e.message + '.'); });
      };
      next();
    };
    add('Export to PandEH', 'Send this tagset (tags, colours, weights, hidden and watched, as saved on the site) to PandEH\x27s Tag highlights',
      function () { return [menu ? menu.value : '']; });
    if (sets.length > 1) add('Export all ' + sets.length + ' tagsets', 'Reads each tagset\x27s page, a few seconds apart, and sends them together', function () { return sets; });
    bar.appendChild(said);
    list.parentNode.insertBefore(bar, list);
    return;
  }

  // ---- E-Hentai's and ExHentai's torrent popup ---------------------------------------
  //
  // gallerytorrents.php?gid=<gid>&t=<token>: the list, and each torrent's Information
  // page. A link's click gives the personalized torrent (its onclick's address; your stats
  // are recorded with it), and that is the one sent. A torrent made for an older version
  // (the gallery number in its address is not this one's: "Outdated Torrents") says so.
  if (location.pathname.indexOf('/gallerytorrents.php') === 0) {
    const q = new URLSearchParams(location.search);
    const gid = q.get('gid');
    const token = q.get('t');
    if (gid && /^[0-9a-f]{10}$/.test(token || '')) {
      const galleryUrl = location.origin + '/g/' + gid + '/' + token + '/';
      const seen = {};
      document.querySelectorAll('a[href*="/torrent/"], a[href*="ehtracker.org/get/"]').forEach(function (a) {
        // A torrent's Information page: its Personalized link only (the Redistributable one
        // has no stats recorded).
        if (/^\s*Redistributable/i.test(a.textContent)) return;
        const onclick = (a.getAttribute('onclick') || '').match(/document\.location='([^']+)'/);
        const url = onclick ? onclick[1] : a.href;
        if (seen[url]) return;
        seen[url] = true;
        const made = (url.match(/\/(?:torrent|get)\/(\d+)\//) || [])[1];
        torrentButton(a, url, function () { return { gallery_url: galleryUrl, outdated: !!made && made !== gid }; });
      });
    }
    return;
  }

  if (location.pathname.indexOf('/favorites.php') === 0) {
    const notes = [];
    document.querySelectorAll('div.glfnote[id^="favnote_"]').forEach(function (d) {
      const gid = parseInt(d.id.slice(8), 10);
      const note = d.textContent.trim().replace(/^Note:\s*/, '');
      // Every gallery here is a favorite: all are sent, "" for no note, with its category (the
      // name the site gives its date as a title).
      const date = document.getElementById('posted_' + gid);
      if (gid) notes.push([gid, note, (date && date.getAttribute('title')) || '']);
    });
    if (notes.length) call('/api/favnotes', { notes: notes }, function () {});
    return;
  }

  // ---- The favorites popup: its note to PandEH -------------------------------
  //
  // gallerypopups.php?gid=<gid>&t=<token>&act=addfav. Apply Changes sends what is in the
  // Favorite Note box to PandEH, as your comment on the gallery linked to this one,
  // then the form goes on to the site as usual (also when PandEH is not running).

  if (location.pathname.indexOf('/gallerypopups.php') === 0 && /[?&]act=addfav\b/.test(location.search)) {
    const gid = (location.search.match(/[?&]gid=(\d+)/) || [])[1];
    const token = (location.search.match(/[?&]t=([0-9a-f]+)/) || [])[1];
    const form = document.getElementById('galpop');
    const box = form && form.querySelector('textarea[name="favnote"]');
    if (gid && token && form && box) {
      let sent = false;
      form.addEventListener('submit', function (ev) {
        if (sent) return;
        ev.preventDefault();
        sent = true;
        // The Apply Changes button is part of what the site expects to receive.
        const submitter = ev.submitter || form.querySelector('input[name="apply"]');
        let gone = false;
        function proceed() {
          if (gone) return;
          gone = true;
          if (form.requestSubmit) form.requestSubmit(submitter); else form.submit();
        }
        // The category picked (its name beside the radio), or none for Remove from Favorites.
        const picked = form.querySelector('input[name="favcat"]:checked');
        let category = null;
        if (picked && picked.value !== 'favdel') {
          // Two elements open it: its coloured icon (no text), then its name.
          const label = Array.prototype.find.call(form.querySelectorAll('div[onclick]'), function (d) { return (d.getAttribute('onclick') || '').indexOf("'" + picked.id + "'") >= 0 && d.textContent.trim(); });
          category = label ? label.textContent.trim() : '';
        }
        const link = location.origin + '/g/' + gid + '/' + token + '/';
        call('/api/favorite', { url: link, category: category }, function () {
          call('/api/favnote', { url: link, note: box.value }, function () { proceed(); });
        });
        // Never held up for long by PandEH.
        setTimeout(proceed, 3000);
      });
      // The popup's own shortcut: clicking the category that is already selected saves at
      // once, past Apply Changes (and so past the listener above). Caught first here, it
      // saves through Apply Changes instead, note and all.
      const checked = form.querySelector('input[name="favcat"]:checked');
      let last = checked ? checked.id : '';
      document.addEventListener('click', function (ev) {
        const r = ev.target;
        if (!r || r.name !== 'favcat' || !form.contains(r)) return;
        if (r.id !== last) { last = r.id; return; }
        ev.stopPropagation();
        const apply = form.querySelector('input[name="apply"]');
        if (form.requestSubmit) form.requestSubmit(apply); else form.dispatchEvent(new Event('submit', { cancelable: true }));
      }, true);
    }
    return;
  }

  // ---- The archive download: hand it to PandEH -----------------------------
  //
  // archiver.php offers Original / Resample (or, with "Original, manual start" in
  // the site's settings, is skipped). Either way the archive server then shows a
  // "ready" page, <x>.hath.network/archive/<gid>/<key>/<n>/<0|1>, whose link
  // (the same with ?start=1) is the file. Nothing here clicks anything for you:
  // the script only acts on that link, and only when it is there. "Original with PandEH"
  // and "Resample with PandEH" on the first page are the site's own button and that link
  // in one click.
  //
  // If PandEH cannot take it, the browser downloads it as usual; the gallery
  // was already sent when Archive Download was clicked, so a scan still links it.

  const onArchiver = location.pathname.indexOf('/archiver.php') === 0;
  const onArchiveServer = /(^|\.)hath\.network$/.test(location.hostname) && location.pathname.indexOf('/archive/') === 0;
  if (onArchiver || onArchiveServer) {
    const gid = onArchiver
      ? (location.search.match(/[?&]gid=(\d+)/) || [])[1]
      : (location.pathname.match(/^\/archive\/(\d+)\//) || [])[1];
    let gallery = null;
    try {
      const saved = gid ? GM_getValue('gallery:' + gid, null) : null;
      gallery = saved ? JSON.parse(saved) : null;
    } catch (e) { /* nothing saved */ }

    // The file itself: an archive server link with ?start=1.
    function isFileLink(a) {
      try {
        const u = new URL(a.href, location.href);
        return /(^|\.)hath\.network$/.test(u.hostname) && u.pathname.indexOf('/archive/') === 0 && /[?&]start=1\b/.test(u.search);
      } catch (e) {
        return false;
      }
    }

    // The file name the server shows, without .zip, for downloads with no gallery data.
    function shownName() {
      const s = document.querySelector('#db strong');
      return s ? s.textContent.trim().replace(/\.(zip|cbz|rar|7z)$/i, '') : '';
    }

    function handOver(a, note) {
      note.textContent = 'Sending to PandEH…';
      call('/api/download', { archive_url: a.href, gallery: gallery, name: shownName() }, function (v, err) {
        if (err) {
          // Not taken: download it in the browser after all, so nothing is left waiting.
          note.textContent = err + ' — downloading in the browser instead.';
          location.href = a.href;
          return;
        }
        if (v.status === 'held') {
          note.textContent = v.note + '. Held in PandEH\x27s Downloads: choose "Download anyway" there to download it again.';
        } else {
          note.textContent = 'Downloading in PandEH: ' + v.name + (v.note ? ' (' + v.note + ')' : '') + '. You can close this window.';
        }
      });
    }

    // An archive was asked for with PandEH's button a moment ago: once, for this gallery.
    const ASKED = 'original:' + gid;
    function askedFor() {
      const at = gid ? Number(GM_getValue(ASKED, 0)) : 0;
      if (at) GM_setValue(ASKED, 0);
      return Date.now() - at < 30 * 60000;
    }

    // Opened from ExHentai, and E-Hentai has nothing to offer: a gallery only ExHentai
    // shows, or no sign-in here. Its own page then, once. Never when an archive may have
    // been asked for already (the site's settings can skip the choices).
    function backToEx() {
      const from = 'archiver-ex:' + gid;
      const at = gid && SITE === 'e-hentai.org' ? Number(GM_getValue(from, 0)) : 0;
      if (!at) return false;
      GM_setValue(from, 0);
      if (Date.now() - at > 5 * 60000 || document.querySelector('input[name="dltype"], #continue') ||
        document.documentElement.innerHTML.indexOf('hath.network') >= 0) return false;
      location.replace(location.href.replace('//e-hentai.org', '//exhentai.org'));
      return true;
    }

    // The archive page's choices, straight to PandEH: a button like the site's own above
    // each of them. The first things Tab reaches on the page, the original before the
    // resample, as Tab and Enter are the quick way through.
    function offerArchives() {
      let sent = false;
      document.querySelectorAll('form input[name="dltype"]').forEach(function (kind) {
        const what = { org: 'Original', res: 'Resample' }[kind.value];
        const form = kind.form;
        const site = form && form.querySelector('input[type="submit"]');
        if (!what || !site) return;
        const row = document.createElement('div');
        row.style.cssText = 'margin:3px auto';
        const button = document.createElement('input');
        button.type = 'button';
        button.tabIndex = 1;
        button.value = what + ' with PandEH';
        button.title = 'Asks the site for this archive, as its own button below does, and downloads it with PandEH';
        button.style.cssText = 'width:180px;font-weight:bold';
        button.addEventListener('click', function () {
          // Pressed twice, it is still asked for once.
          if (sent) return;
          sent = true;
          button.value = 'Asking for it…';
          GM_setValue(ASKED, Date.now());
          site.click();
        });
        row.appendChild(button);
        form.parentNode.insertBefore(row, form);
      });
    }

    function offer(a) {
      if (a.dataset.pandeh) return;
      a.dataset.pandeh = '1';
      const note = document.createElement('div');
      note.style.cssText = 'margin:8px 0;font-weight:bold';
      const button = document.createElement('a');
      button.href = '#';
      button.textContent = 'Download with PandEH';
      button.addEventListener('click', function (ev) {
        ev.preventDefault();
        handOver(a, note);
      });
      note.appendChild(button);
      // Above the site's own link, which is left alone: it downloads in the browser as usual.
      a.parentNode.insertBefore(note, a);
      if (askedFor()) handOver(a, note);
    }

    function look() {
      document.querySelectorAll('a[href]').forEach(function (a) {
        if (isFileLink(a)) offer(a);
      });
    }
    if (onArchiver && backToEx()) return;
    if (onArchiver) offerArchives();
    look();
    // A page that fills in later ("preparing…") is watched until the link appears.
    new MutationObserver(look).observe(document.body, { childList: true, subtree: true });
    return;
  }

  // ---- On the page ------------------------------------------------------------

  const box = document.querySelector('#gd5');
  if (!box) return;
  // Archive Download on ExHentai through E-Hentai, unless that is turned off, or the script
  // is there (it couldn't come back for a gallery E-Hentai doesn't have).
  const viaEh = SITE === 'exhentai.org' && OPTIONS.viaEh && OPTIONS.off.indexOf('e-hentai.org') < 0;
  if (viaEh) {
    box.querySelectorAll('a[onclick*="archiver.php"]').forEach(function (a) {
      a.setAttribute('onclick', a.getAttribute('onclick').replace('//exhentai.org/archiver.php', '//e-hentai.org/archiver.php'));
    });
  }
  // The links go in the panel of links on the right, spaced evenly with the site's own
  // (below). What PandEH says goes on a line of its own across the bottom of the
  // gallery's box, where long messages fit.
  const row = document.createElement('p');
  row.className = 'g2';
  row.innerHTML = '<img src="https://ehgt.org/g/mr.gif"> <a href="#">Send to PandEH</a>';
  box.appendChild(row);
  // Not the default way: the gallery image by image, for when Archive Download won't do
  // (no GP, no archive). Each picture counts against the image limit.
  const imagesRow = document.createElement('p');
  imagesRow.className = 'g2';
  imagesRow.innerHTML = '<img src="https://ehgt.org/g/mr.gif"> <a href="#" title="Download images with PandEH: one picture at a time, slowly; each counts against your image limit. Archive Download stays the usual way.">Download images</a>';
  box.appendChild(imagesRow);
  // Every link in the panel, the site's and these, evenly spaced from the panel's top to
  // the bottom of the gallery's box (the site's own uneven group spacing set aside), so all
  // fit and none is squeezed. The height is measured: the panel's own is only as tall as
  // what is in it, the fixed one being its surroundings'.
  const gm = box.closest('.gm');
  if (gm) {
    const gs = getComputedStyle(gm);
    const bottom = gm.getBoundingClientRect().bottom - parseFloat(gs.paddingBottom || 0) - parseFloat(gs.borderBottomWidth || 0);
    const room = Math.floor(bottom - box.getBoundingClientRect().top);
    if (room > 0) {
      box.style.boxSizing = 'border-box';
      box.style.height = room + 'px';
      box.style.display = 'flex';
      box.style.flexDirection = 'column';
      box.style.justifyContent = 'space-evenly';
      box.querySelectorAll(':scope > p').forEach(function (p) {
        p.style.marginTop = '0';
        p.style.marginBottom = '0';
        p.style.paddingTop = '0';
        p.style.paddingBottom = '0';
      });
    }
  }
  // The status line, across the bottom of the gallery's box: in the font, size and weight
  // of the gallery's details (Posted, Language, …), its text lined up with theirs.
  const status = document.createElement('div');
  const line = gm ? getComputedStyle(gm).borderTopColor : '#000';
  const detail = document.querySelector('#gdd .gdt2') || document.querySelector('#gdd td');
  const df = detail ? getComputedStyle(detail) : null;
  status.style.cssText = 'clear:both;margin:0 12px;padding:8px 6px 6px;text-align:left;border-top:1px solid ' + line;
  if (df) {
    status.style.fontFamily = df.fontFamily;
    status.style.fontSize = df.fontSize;
    status.style.fontWeight = df.fontWeight;
  }
  (gm || box).appendChild(status);
  // Lined up with the details: measured again once the page has settled, since the
  // columns can still move after this runs (E-Hentai's styles and cover loading later,
  // a style that hides the cover), and when the window is resized.
  const details = document.querySelector('#gdd');
  const align = () => {
    if (!details) return;
    status.style.paddingLeft = '';
    const shift = details.getBoundingClientRect().left - status.getBoundingClientRect().left;
    status.style.paddingLeft = Math.max(6, Math.round(shift)) + 'px';
  };
  align();
  window.addEventListener('load', align);
  window.addEventListener('resize', align);
  [250, 1000, 2500].forEach((ms) => setTimeout(align, ms));

  // "PandEH Status: …": checked on opening the page (below), "Ready" only once
  // PandEH has answered.
  status.dataset.prefix = 'PandEH Status: ';
  function say(msg) { status.textContent = status.dataset.prefix + msg; }
  say('checking…');

  imagesRow.querySelector('a').addEventListener('click', function (ev) {
    ev.preventDefault();
    const g = readGallery();
    if (!g) return;
    say('Sending to PandEH…');
    call('/api/download', { images: true, gallery: g }, function (v, err) {
      if (err) { say(err); return; }
      say(v.status === 'held'
        ? v.note + '. Held in PandEH\x27s Downloads: choose "Download anyway" there to download it again.'
        : 'Downloading image by image in PandEH: ' + v.name + (v.note ? ' (' + v.note + ')' : ''));
    });
  });

  // Opening the page: is PandEH there, and is the gallery in the library already, or
  // the gallery it replaces? Said before Archive Download is clicked.
  (function () {
    const g = readGallery();
    if (!g) return;
    askStatus(g, function (v, err) {
      if (err) return say(err);
      say((v && v.known ? v.text + '.' : 'Ready' + (staleNote(v) ? '.' : '')) + staleNote(v)); linkStale(status, v);
      openOnClick(status, v);
      if (v && v.download) toArchive(g, v);
    });
    // Its favorite category as this page shows it ("Add to Favorites" when it is not one),
    // so PandEH's favcat: tag follows what you change here.
    const fav = document.getElementById('favoritelink');
    if (fav) {
      const text = fav.textContent.replace(/\s+/g, ' ').trim();
      call('/api/favorite', { url: g.url, category: /add to favorites/i.test(text) || !text ? null : text }, function () {});
    }
  })();

  // Opened by Download the newest version in PandEH (which says so once, just after
  // that click): on to the site's archive choices, as Archive Download opens them, in this
  // tab. Which archive to take, and its cost, stay your choice there.
  function toArchive(g, v) {
    // Newer ones still, listed on the page: the newest of them instead.
    let newest = null;
    document.querySelectorAll('#gnd a[href*="/g/"]').forEach(function (a) {
      const n = parseInt((a.href.match(/\/g\/(\d+)\//) || [])[1], 10);
      if (n && (!newest || n > newest.n)) newest = { n: n, url: a.href };
    });
    if (newest) {
      call('/api/newest', { url: g.url, newest: newest.url }, function (r, err) {
        if (err) return say(v.text + '. The site has a newer one still, listed on this page.');
        location.href = newest.url;
      });
      return;
    }
    let url = null;
    box.querySelectorAll('a').forEach(function (a) {
      const m = (a.getAttribute('onclick') || '').match(/['"]([^'"]*archiver\.php[^'"]*)['"]/);
      if (m) url = new URL(m[1], location.href);
    });
    if (!url || url.pathname !== '/archiver.php' || !/^(e-|ex)hentai\.org$/.test(url.hostname)) {
      return say(v.text + '. Click Archive Download to get it.');
    }
    const gid = (g.url.match(/\/g\/(\d+)\//) || [])[1];
    GM_setValue('gallery:' + gid, JSON.stringify(g));
    if (viaEh) GM_setValue('archiver-ex:' + gid, Date.now());
    say(v.text + '. Opening its archive choices…');
    call('/api/gallery', { gallery: g }, function () { location.href = url.href; });
  }

  // Rating it here (the stars call rating_set(1..10), half stars): the same rating to
  // PandEH, on the copy you have. Nothing is said when it isn't in the library.
  document.addEventListener('click', function (ev) {
    const area = ev.target && ev.target.closest && ev.target.closest('map[name="rating"] area');
    const n = area && ((area.getAttribute('onclick') || '').match(/rating_set\((\d+)\)/) || [])[1];
    if (!n) return;
    const g = readGallery();
    if (!g) return;
    call('/api/rating', { url: g.url, rating: parseInt(n, 10) / 2 }, function (v, err) {
      if (!err && v && v.status === 'saved') say('Rated ' + v.rating + ' in PandEH too: ' + v.folder);
    });
  }, true);

  // "Send to PandEH": link it, or pick which gallery it is.
  row.querySelector('a').addEventListener('click', function (ev) {
    ev.preventDefault();
    const g = readGallery();
    if (g) sendAndPick(g, status);
  });

  // Archive Download: tell PandEH, so the download links up when it arrives.
  box.querySelectorAll('a').forEach(function (a) {
    if ((a.getAttribute('onclick') || '').indexOf('archiver.php') < 0) return;
    a.addEventListener('click', function () {
      const g = readGallery();
      if (!g) return;
      // For the archiver popup, which only knows the gallery number.
      const gid = (g.url.match(/\/g\/(\d+)\//) || [])[1];
      if (gid) GM_setValue('gallery:' + gid, JSON.stringify(g));
      if (gid && viaEh) GM_setValue('archiver-ex:' + gid, Date.now());
      call('/api/gallery', { gallery: g }, function (v, err) {
        say(err ? err : (v.status === 'waiting' ? 'PandEH will link this download when it arrives.' : (v.status === 'linked' ? 'Linked: ' + v.folder : 'Already linked; tags brought up to date.')));
      });
    }, true);
  });
})();
