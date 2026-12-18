// ==UserScript==
// @name         Idlarr-rs
// @namespace    idlarr
// @version      {{VERSION}}
// @description  Reports authenticated visits to Idlarr.
// @author       you
// @run-at       document-idle
// @grant        GM_xmlhttpRequest
// @grant        GM_getValue
// @grant        GM_setValue
// @grant        unsafeWindow
//
// {{MATCHES}}
// {{CONNECTION}}
// ==/UserScript==

(function () {
  'use strict';

  const ENDPOINT = "{{ENDPOINT}}";
  const TOKEN = "{{TOKEN}}";
  const COOLDOWN = 5 * 60 * 1000;
  const RECHECK = 30 * 1000;
  const WATCH_MS = 10000;

  const SITES = [/*SITES*/];

  const site = SITES.find(s => (s.hosts || [s.host]).some(h =>
    location.hostname === h || location.hostname.endsWith("." + h)));
  if (!site) return;

  const SEL_KEY = `idl_${site.id}_sel`;
  const cachedSel = GM_getValue(SEL_KEY, null);
  if (typeof cachedSel === 'string') site.authSel = cachedSel;

  function applySel(sel) {
    if (typeof sel !== 'string') return;
    if (GM_getValue(SEL_KEY, null) !== sel) GM_setValue(SEL_KEY, sel);
    if ((site.authSel || '') === sel) return;
    site.authSel = sel;
    console.log(`[idlarr] ${site.id} selector: ${sel || 'generic heuristic'}`);
    checkAuth();
  }

  function selMatches(sel) {
    try { return document.querySelectorAll(sel).length; } catch (_) { return 0; }
  }

  const LOGOUT_ATTR = [
    'a[href*="logout" i]', 'a[href*="lout.php" i]', 'a[href*="signout" i]',
    'form[action*="logout" i]', 'form[action*="lout.php" i]', 'form[action*="signout" i]',
    'button[formaction*="logout" i]', 'button[formaction*="lout.php" i]',
  ].join(',');
  const LOGOUT_TEXT = /^(log|sign)\s*-?\s*out$/i;

  function findLogout() {
    const byAttr = document.querySelector(LOGOUT_ATTR);
    if (byAttr) return byAttr;
    for (const el of document.querySelectorAll('a, button, [role="button"]')) {
      if (LOGOUT_TEXT.test((el.textContent || '').trim())) return el;
    }
    return null;
  }

  function isVisible(el) {
    return !!(el && (el.offsetWidth || el.offsetHeight || el.getClientRects().length));
  }

  function visiblePasswordFields() {
    return [...document.querySelectorAll('input[type="password"]')].filter(isVisible);
  }

  function isAuthed() {
    if (visiblePasswordFields().length === 1) return false;
    if (site.authSel) return selMatches(site.authSel) > 0;
    return !!findLogout();
  }

  function send(kind, extra, cooldown) {
    cooldown = cooldown || COOLDOWN;
    const key = `idl_${site.id}_${kind}`;
    const last = Number(GM_getValue(key, 0));
    if (Date.now() - last < cooldown) {
      const mins = ((cooldown - (Date.now() - last)) / 60000).toFixed(1);
      console.log(`[idlarr] ${site.id} ${kind} debounced locally, ${mins}m left`);
      return false;
    }

    GM_xmlhttpRequest({
      method: 'POST',
      url: ENDPOINT,
      headers: {
        'Content-Type': 'application/json',
        'Authorization': `Bearer ${TOKEN}`,
      },
      data: JSON.stringify({
        tracker: site.id,
        kind,
        v: GM_info.script.version,
        ...(extra || {}),
      }),
      timeout: 10000,
      onload: res => {
        if (res.status >= 200 && res.status < 300) {
          GM_setValue(key, Date.now());
          let deduped = false, body = null;
          try { body = JSON.parse(res.responseText); } catch (_) {}
          if (body) { deduped = !!body.deduped; applySel(body.authSel); }
          console.log(`[idlarr] ${site.id} ${kind} ` +
                      (deduped ? 'already on record (server dedupe)' : 'recorded'));
        } else {
          if (res.status >= 400 && res.status < 500) {
            GM_setValue(key, Date.now() + COOLDOWN - cooldown);
          }
          console.warn(`[idlarr] ${res.status}: ${res.responseText}`);
        }
      },
      onerror: () => console.warn('[idlarr] endpoint unreachable'),
      ontimeout: () => console.warn('[idlarr] endpoint timeout'),
    });
    return true;
  }

  const FRAMEWORK = /^(mat|mdc|cdk|ng|v|el|ant|chakra|css|sc|jsx|tw|fa|fas|far|ti|bi|icon|svg|is|has|js)[-_]|^Mui[A-Z]/;
  const GENERATED = /\d{3,}|[-_](?=[a-z0-9]*\d)[a-z0-9]{5,}$/i;
  const SIGNED_OUT = /(^|-)(log-?in|sign-?in|sign-?up|register|guest|anon(ymous)?|forgot|reset|recover)(-|$)/;
  const SIGNED_OUT_TEXT = /log\s*in|sign\s*in|sign\s*up|register|create\s+an?\s+account/i;
  const MEMBER = [
    [/(^|-)(log|sign)-?out(-|$)/, 5],
    [/(^|-)(profile|avatar|username)(-|$)/, 4],
    [/(^|-)(user|account|member)(-|$)/, 3],
    [/(^|-)(inbox|notifications?|ratio|bonus|invites?)(-|$)/, 2],
  ];

  function signedInCandidates() {
    const found = new Map();
    for (const el of document.querySelectorAll('[class],[id]')) {
      const names = [];
      if (el.id) names.push(['#', el.id]);
      for (const c of el.classList || []) names.push(['.', c]);
      const tag = el.tagName.toLowerCase();
      for (const [sigil, name] of names) {
        if (name.length > 60 || FRAMEWORK.test(name) || GENERATED.test(name)) continue;
        const norm = name.replace(/([a-z0-9])([A-Z])/g, '$1-$2')
                         .replace(/_/g, '-').toLowerCase();
        if (SIGNED_OUT.test(norm)) continue;
        const hit = MEMBER.find(([re]) => re.test(norm));
        if (!hit) continue;
        const sel = (sigil === '#' ? '' : tag) + sigil + CSS.escape(name);
        if (sel.length > 120 || found.has(sel)) continue;
        const n = selMatches(sel);
        if (n < 1 || n > 3 || !isVisible(el)) continue;
        if (SIGNED_OUT_TEXT.test((el.textContent || '').slice(0, 200))) continue;
        found.set(sel, hit[1] + (n === 1 ? 1 : 0) +
                       (tag === 'button' || tag === 'a' ? 1 : 0));
      }
    }
    return [...found.entries()].sort((a, b) => b[1] - a[1])
                               .slice(0, 3).map(e => e[0]);
  }

  let authSent = false;

  function checkAuth() {
    if (authSent) return true;
    if (!isAuthed()) return false;
    send('auth');
    authSent = true;
    return true;
  }

  function watchForAuth() {
    if (authSent) return;
    let queued = false;
    const obs = new MutationObserver(() => {
      if (queued) return;
      queued = true;
      requestAnimationFrame(() => {
        queued = false;
        if (checkAuth()) stop();
      });
    });
    obs.observe(document.documentElement, { childList: true, subtree: true });
    const timer = setTimeout(() => {
      stop();
      if (authSent) return;
      if (visiblePasswordFields().length === 1 && findLogout()) {
        console.warn(`[idlarr] ${site.id}: auth declined on ${location.pathname}`);
        send('veto', { path: location.pathname.slice(0, 120) });
        return;
      }
      const fields = visiblePasswordFields().length;
      if (fields === 1) {
        console.log(`[idlarr] ${site.id}: login form on ${location.pathname}`);
        send('blind', { login: true }, RECHECK);
        return;
      }
      console.warn(`[idlarr] ${site.id}: no logout affordance after ${WATCH_MS / 1000}s`);
      if (fields === 0) {
        const path = location.pathname.slice(0, 120);
        const report = () => send(
          'blind', site.authSel ? { path, sel: site.authSel }
                                : { path, cand: signedInCandidates() }, RECHECK);
        if (!report()) {
          setTimeout(() => { if (!authSent && !checkAuth()) report(); }, RECHECK);
        }
      }
    }, WATCH_MS);
    function stop() { obs.disconnect(); clearTimeout(timer); }
  }

  function onSpaNav() {
    if (authSent) return;
    send('visit');
    if (!checkAuth()) watchForAuth();
  }
  for (const fn of ['pushState', 'replaceState']) {
    const orig = history[fn];
    history[fn] = function () { const r = orig.apply(this, arguments); onSpaNav(); return r; };
  }
  window.addEventListener('popstate', onSpaNav);

  function report() {
    const found = findLogout();
    return {
      site: site.id,
      host: location.hostname,
      isAuthed: isAuthed(),
      authAlreadyHandled: authSent,
      authSel: site.authSel || '(generic heuristic)',
      authSelMatches: site.authSel ? selMatches(site.authSel) : null,
      signedInCandidates: signedInCandidates(),
      logoutFound: !!found,
      logoutHTML: found ? found.outerHTML.slice(0, 180) : null,
      visiblePasswordFields: visiblePasswordFields().length,
      candidates: [...document.querySelectorAll('a, button, form, input[type=submit]')]
        .filter(e => /log\s*-?\s*out|sign\s*-?\s*out|\blout\b/i.test(
          (e.textContent || '') + ' ' + (e.getAttribute('href') || '') + ' ' +
          (e.getAttribute('action') || '') + ' ' + (e.value || '')))
        .slice(0, 6).map(e => e.outerHTML.slice(0, 180)),
    };
  }
  try { unsafeWindow.__idlarr = report; } catch (_) {}

  console.log(`[idlarr] ${site.id} active on ${location.hostname} — run __idlarr() for detail`);
  send('visit');
  if (!checkAuth()) {
    console.log(`[idlarr] ${site.id} not authed at idle — watching ${WATCH_MS / 1000}s`);
    watchForAuth();
  }
})();
