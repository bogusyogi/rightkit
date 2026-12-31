(function (request) {
  'use strict';
  var NS = '__rk';
  var SECRET = typeof request.secret === 'string' ? request.secret : '';
  var MAX_TEXT = 65536;
  var MAX_ATTR = 2048;

  function fail(code, message) {
    var e = new Error(message);
    e.rkCode = code;
    throw e;
  }

  function norm(s) {
    return String(s == null ? '' : s).replace(/\s+/g, ' ').trim();
  }

  function isSecret(el) {
    if (!SECRET) return false;
    try {
      return !!el.closest(SECRET);
    } catch (e) {
      return true;
    }
  }

  function hasSecretInside(el) {
    if (!SECRET) return false;
    try {
      return !!el.querySelector(SECRET);
    } catch (e) {
      return true;
    }
  }

  function plainText(el) {
    if (isSecret(el)) return '';
    if (hasSecretInside(el)) {
      var copy = el.cloneNode(true);
      var kill = copy.querySelectorAll(SECRET);
      for (var i = 0; i < kill.length; i++) {
        if (kill[i].parentNode) kill[i].parentNode.removeChild(kill[i]);
      }
      return String(copy.textContent || '');
    }
    return String(el.textContent || '');
  }

  function shownText(el) {
    if (isSecret(el)) return '';
    var tag = el.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return '';
    if (hasSecretInside(el)) return plainText(el);
    var t = el.innerText;
    if (t == null || t === '') t = el.textContent;
    return String(t == null ? '' : t);
  }

  var IMPLICIT = {
    A: 'link', BUTTON: 'button', H1: 'heading', H2: 'heading', H3: 'heading', H4: 'heading',
    H5: 'heading', H6: 'heading', SELECT: 'combobox', TEXTAREA: 'textbox', SUMMARY: 'button',
    IMG: 'img', UL: 'list', OL: 'list', LI: 'listitem', NAV: 'navigation', MAIN: 'main',
    HEADER: 'banner', FOOTER: 'contentinfo', ASIDE: 'complementary', FORM: 'form',
    TABLE: 'table', DIALOG: 'dialog', OPTION: 'option', PROGRESS: 'progressbar',
    DETAILS: 'group', FIELDSET: 'group', SECTION: 'region', ARTICLE: 'article', LABEL: 'label'
  };
  var INPUT_ROLES = {
    button: 'button', submit: 'button', reset: 'button', image: 'button', checkbox: 'checkbox',
    radio: 'radio', range: 'slider', number: 'spinbutton', search: 'searchbox', email: 'textbox',
    tel: 'textbox', url: 'textbox', text: 'textbox', password: 'textbox'
  };

  function roleOf(el) {
    var explicit = el.getAttribute('role');
    if (explicit) return explicit.trim().split(/\s+/)[0];
    var tag = el.tagName;
    if (tag === 'INPUT') {
      var type = (el.getAttribute('type') || 'text').toLowerCase();
      return INPUT_ROLES[type] || '';
    }
    if (tag === 'A' && !el.hasAttribute('href')) return '';
    return IMPLICIT[tag] || '';
  }

  // The label an element is given, or null. Secret text inside a label is left out.
  function labelOf(el) {
    var label = el.getAttribute('aria-label');
    if (label) return norm(label);
    var by = el.getAttribute('aria-labelledby');
    if (by) {
      var parts = [];
      by.split(/\s+/).forEach(function (id) {
        var node = document.getElementById(id);
        if (node) parts.push(norm(plainText(node)));
      });
      if (parts.length) return parts.join(' ');
    }
    if (el.labels && el.labels.length) return norm(plainText(el.labels[0]));
    return null;
  }

  function nameOf(el) {
    var label = labelOf(el);
    if (label !== null) return label;
    var tag = el.tagName;
    if (tag === 'IMG') return norm(el.getAttribute('alt'));
    if (tag === 'INPUT') {
      var type = (el.getAttribute('type') || 'text').toLowerCase();
      if (!isSecret(el) && (type === 'button' || type === 'submit' || type === 'reset')) {
        return norm(el.value);
      }
      return norm(el.getAttribute('placeholder') || el.getAttribute('title'));
    }
    if (tag === 'TEXTAREA' || tag === 'SELECT') {
      return norm(el.getAttribute('placeholder') || el.getAttribute('title'));
    }
    var text = norm(plainText(el));
    if (text) return text;
    return norm(el.getAttribute('title'));
  }

  // The document the locators search: the page, or the one inside `request.frame`.
  function root() {
    if (request.frame === undefined || request.frame === null) return document;
    var frame = document.querySelector(String(request.frame));
    if (!frame) fail('frame_not_found', 'no frame matches the frame selector');
    var inner = null;
    try {
      inner = frame.contentDocument;
    } catch (e) {}
    if (!inner) fail('frame_unreadable', 'the page cannot read the document inside this frame');
    return inner;
  }

  function byText(text) {
    var want = norm(text);
    var all = root().querySelectorAll('body *');
    var hits = [];
    for (var i = 0; i < all.length; i++) {
      var el = all[i];
      var tag = el.tagName;
      if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEMPLATE') continue;
      if (!hasSecretInside(el) && !isSecret(el) && (el.textContent || '').length < want.length) continue;
      if (norm(plainText(el)) === want) hits.push(el);
    }
    return hits.filter(function (el) {
      return !hits.some(function (other) {
        return other !== el && el.contains(other);
      });
    });
  }

  function resolve(loc) {
    if (!loc || typeof loc !== 'object') fail('bad_locator', 'a locator needs selector, role or text');
    var given = ['selector', 'role', 'text'].filter(function (k) {
      return loc[k] !== undefined && loc[k] !== null;
    });
    if (given.length !== 1) fail('bad_locator', 'a locator takes exactly one of selector, role or text');
    var kind = given[0];
    if (kind === 'selector') {
      if (typeof loc.selector !== 'string') fail('bad_locator', 'selector must be a string');
      return Array.prototype.slice.call(root().querySelectorAll(loc.selector));
    }
    if (kind === 'role') {
      var spec = typeof loc.role === 'string' ? { role: loc.role } : loc.role;
      if (!spec || typeof spec.role !== 'string') fail('bad_locator', 'role takes {role, name?}');
      var want = spec.name === undefined || spec.name === null ? null : norm(spec.name);
      var out = [];
      var all = root().querySelectorAll('*');
      for (var i = 0; i < all.length; i++) {
        if (roleOf(all[i]) !== spec.role) continue;
        if (want !== null && nameOf(all[i]) !== want) continue;
        out.push(all[i]);
      }
      return out;
    }
    if (typeof loc.text !== 'string') fail('bad_locator', 'text must be a string');
    return byText(loc.text);
  }

  function boxOf(r) {
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  }

  function isVisible(el, r) {
    r = r || el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    if (typeof el.checkVisibility === 'function') {
      return el.checkVisibility({ checkVisibilityCSS: true });
    }
    var cs = getComputedStyle(el);
    return cs.visibility !== 'hidden' && cs.display !== 'none';
  }

  function clip(s, n) {
    s = String(s);
    return s.length > n ? s.slice(0, n) : s;
  }

  function stateOf(el, secret) {
    var tag = el.tagName;
    var checked = null;
    if (tag === 'INPUT' && typeof el.checked === 'boolean') checked = el.checked;
    else if (el.hasAttribute('aria-checked')) checked = el.getAttribute('aria-checked') === 'true';
    var disabled = el.getAttribute('aria-disabled') === 'true';
    try {
      disabled = disabled || el.matches(':disabled');
    } catch (e) {
      disabled = disabled || !!el.disabled;
    }
    var value = null;
    if (!secret && (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT')) {
      value = clip(el.value, MAX_TEXT);
    }
    var open = null;
    if (typeof el.open === 'boolean') open = el.open;
    else if (el.hasAttribute('aria-expanded')) open = el.getAttribute('aria-expanded') === 'true';
    return { checked: checked, disabled: disabled, value: value, open: open, focused: el === document.activeElement };
  }

  var STYLE_PROPS = ['outline-style', 'outline-width', 'outline-color', 'color', 'background-color', 'box-shadow', 'opacity', 'visibility', 'display', 'font-size', 'line-height', 'transition-duration'];

  function stylesOf(el) {
    var want = Array.isArray(request.styles) ? request.styles : [];
    var cs = getComputedStyle(el);
    var out = {};
    for (var i = 0; i < want.length; i++) {
      if (STYLE_PROPS.indexOf(want[i]) < 0) fail('bad_request', 'style property ' + want[i] + ' is not allowed');
      out[want[i]] = cs.getPropertyValue(want[i]);
    }
    return out;
  }

  function entryOf(e) {
    return { name: e.name, type: e.entryType, startTime: e.startTime, duration: e.duration };
  }

  // The last part of an address: a document's own path stays out.
  function fileOf(url) {
    return String(url || '').split(/[?#]/)[0].split('/').pop();
  }

  // Frames that kept the page from reacting, with the scripts that took the time. The first call
  // starts the record, which begins with the frames the browser kept from before. Chromium only.
  function longFrames() {
    var key = '__rightkitQaLongFrames';
    if (window[key]) return window[key];
    var frames = [];
    Object.defineProperty(window, key, { value: frames });
    var types = (window.PerformanceObserver && PerformanceObserver.supportedEntryTypes) || [];
    if (types.indexOf('long-animation-frame') < 0) return frames;
    new PerformanceObserver(function (list) {
      list.getEntries().forEach(function (f) {
        if (frames.length >= 200) return;
        frames.push({
          startTime: f.startTime,
          duration: f.duration,
          blockingDuration: f.blockingDuration,
          renderStart: f.renderStart,
          styleAndLayoutStart: f.styleAndLayoutStart,
          scripts: Array.prototype.slice.call(f.scripts, 0, 12).map(function (s) {
            return {
              duration: s.duration,
              invoker: clip(fileOf(s.invoker), 120),
              fn: clip(s.sourceFunctionName, 120),
              file: clip(fileOf(s.sourceURL), 120),
              at: s.sourceCharPosition,
              forcedLayout: s.forcedStyleAndLayoutDuration
            };
          })
        });
      });
    }).observe({ type: 'long-animation-frame', buffered: true });
    return frames;
  }

  function timing() {
    var nav = performance.getEntriesByType('navigation')[0];
    var navigation = null;
    if (nav) {
      navigation = entryOf(nav);
      ['domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'requestStart', 'responseStart', 'responseEnd', 'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd', 'transferSize', 'encodedBodySize', 'decodedBodySize'].forEach(function (k) {
        navigation[k] = nav[k];
      });
      navigation.navType = nav.type;
    }
    var paints = performance.getEntriesByType('paint').map(entryOf);
    var byName = function (n) {
      for (var i = 0; i < paints.length; i++) if (paints[i].name === n) return paints[i].startTime;
      return null;
    };
    return {
      ok: true,
      navigation: navigation,
      paint: paints,
      firstPaint: byName('first-paint'),
      firstContentfulPaint: byName('first-contentful-paint'),
      longFrames: longFrames(),
      now: performance.now()
    };
  }

  function describe(el) {
    var r = el.getBoundingClientRect();
    var secret = isSecret(el);
    var text = shownText(el);
    var truncated = false;
    if (text.length > MAX_TEXT) {
      text = text.slice(0, MAX_TEXT);
      truncated = true;
    }
    var attrs = {};
    var list = el.attributes;
    for (var i = 0; i < list.length && i < 64; i++) {
      if (secret && list[i].name === 'value') continue;
      attrs[list[i].name] = clip(list[i].value, MAX_ATTR);
    }
    var described = {
      tag: el.tagName.toLowerCase(),
      text: text,
      truncated: truncated,
      attrs: attrs,
      visible: isVisible(el, r),
      box: boxOf(r),
      state: stateOf(el, secret)
    };
    if (Array.isArray(request.styles)) described.style = stylesOf(el);
    if (el.tagName === 'IMG') {
      described.image = { complete: el.complete, naturalWidth: el.naturalWidth, naturalHeight: el.naturalHeight };
    }
    var scroller = scrollerOf(el);
    described.scroll = scroller
      ? { top: scroller.scrollTop, left: scroller.scrollLeft, height: scroller.scrollHeight, clientHeight: scroller.clientHeight }
      : null;
    return described;
  }

  // The nearest box that scrolls this element, itself included, else the page's own scroller.
  function scrollerOf(el) {
    for (var n = el; n; n = n.parentElement) {
      var overflow = getComputedStyle(n).overflowY;
      if ((overflow === 'auto' || overflow === 'scroll') && n.scrollHeight > n.clientHeight) return n;
    }
    return el.ownerDocument.scrollingElement;
  }

  // Where the caret is, counted in characters from the start of the located element.
  function caret() {
    var hosts = resolve(request.locator);
    var s = root().getSelection();
    var anchor = s && s.rangeCount ? s.anchorNode : null;
    var host = null;
    for (var i = 0; anchor && i < hosts.length && !host; i++) if (hosts[i].contains(anchor)) host = hosts[i];
    var active = root().activeElement;
    var out = { ok: true, count: hosts.length, inside: !!host, offset: null, collapsed: null, focused: false };
    if (!host) return out;
    var range = host.ownerDocument.createRange();
    range.setStart(host, 0);
    range.setEnd(anchor, s.anchorOffset);
    out.offset = range.toString().length;
    out.collapsed = s.isCollapsed;
    out.focused = !!active && active !== host.ownerDocument.body && (host.contains(active) || active.contains(host));
    return out;
  }

  // Uncaught errors since the first `errors` order, which starts the record.
  function errors() {
    var key = NS + 'Errors';
    var started = !window[key];
    if (started) {
      var list = (window[key] = []);
      var keep = function (kind, message) {
        if (list.length < 100) list.push({ kind: kind, message: clip(message, 300) });
      };
      addEventListener('error', function (e) {
        keep('error', e.message || '');
      });
      addEventListener('unhandledrejection', function (e) {
        keep('unhandledrejection', (e.reason && e.reason.message) || e.reason);
      });
    }
    return { ok: true, started: started, errors: window[key] };
  }

  // Does the page's own policy refuse code made at run time and a script from another address?
  // Port 9 of this computer serves nothing, so an allowed script fails to load instead of running.
  function scriptPolicy() {
    var refused = function (run) {
      try {
        run();
        return false;
      } catch (e) {
        return true;
      }
    };
    var out = {
      ok: true,
      evalRefused: refused(function () {
        return (0, eval)('1');
      }),
      functionRefused: refused(function () {
        return new Function('return 1');
      }),
      remoteScript: { decided: false, loaded: false, failed: false, violations: [] }
    };
    var remote = out.remoteScript;
    return new Promise(function (settle) {
      var script = document.createElement('script');
      var timer = 0;
      function finish() {
        clearTimeout(timer);
        document.removeEventListener('securitypolicyviolation', violated);
        script.remove();
        settle(JSON.stringify(out));
      }
      function violated(e) {
        if (String(e.blockedURI).indexOf('https://127.0.0.1:9') !== 0) return;
        remote.violations.push(e.effectiveDirective || e.violatedDirective);
        remote.decided = true;
        setTimeout(finish, 200);
      }
      document.addEventListener('securitypolicyviolation', violated);
      script.onload = function () {
        remote.loaded = remote.decided = true;
        finish();
      };
      script.onerror = function () {
        remote.failed = true;
      };
      timer = setTimeout(finish, request.sliceMs || 15000);
      script.src = 'https://127.0.0.1:9/rightkit-policy-probe.js';
      document.head.appendChild(script);
    });
  }

  function finishAnimations() {
    if (!document.hidden) return;
    var list = document.getAnimations();
    for (var i = 0; i < list.length; i++) {
      var a = list[i];
      var t = a.effect && a.effect.getTiming ? a.effect.getTiming() : null;
      if (a.playState === 'running' && t && t.iterations !== Infinity) {
        try {
          a.finish();
        } catch (e) {}
      }
    }
  }

  function test(loc) {
    var state = request.state || 'present';
    if (state === 'counter') {
      return (window[NS + 'EvN'] || 0) >= request.counter;
    }
    var els = resolve(loc);
    if (state === 'present') return els.length > 0;
    if (state === 'absent') return els.length === 0;
    if (state === 'visible') return els.some(function (el) { return isVisible(el); });
    if (state === 'hidden') return !els.some(function (el) { return isVisible(el); });
    if (els.length === 0) return false;
    var el = els[0];
    var st = stateOf(el, isSecret(el));
    var equals = request.equals;
    if (state === 'checked') return st.checked === (equals === undefined ? true : equals);
    if (state === 'enabled') return !st.disabled === (equals === undefined ? true : equals);
    if (state === 'open') return st.open === (equals === undefined ? true : equals);
    if (state === 'value') return st.value !== null && st.value === equals;
    if (state === 'text') {
      var text = shownText(el);
      if (request.nonEmpty) return text.trim().length > 0;
      return text === equals || norm(text) === norm(equals);
    }
    if (state === 'attribute') {
      if (typeof request.name !== 'string') fail('bad_request', 'state attribute needs a name');
      if (isSecret(el) && request.name === 'value') return false;
      var attr = el.getAttribute(request.name);
      if (equals === undefined) return attr !== null;
      return attr === String(equals);
    }
    fail('bad_request', 'unknown wait state ' + state);
    return false;
  }

  function check() {
    var locs = Array.isArray(request.anyOf) ? request.anyOf : [request.locator];
    if (locs.length === 0) fail('bad_request', 'anyOf needs at least one locator');
    for (var i = 0; i < locs.length; i++) {
      if (test(locs[i])) return i;
    }
    return -1;
  }

  function waitFor() {
    var first = check();
    if (first >= 0) return JSON.stringify({ done: true, which: first, ms: 0 });
    return new Promise(function (settle) {
      var t0 = performance.now();
      var finished = false;
      var observer = null;
      var interval = 0;
      var timer = 0;
      var frame = 0;
      var lastError = null;
      var events = ['input', 'change', 'click', 'keyup', 'keydown', 'transitionend', 'animationend', 'load', 'focusin', 'focusout', 'scroll', 'pointerup'];

      function finish(done, which) {
        if (finished) return;
        finished = true;
        try {
          if (observer) observer.disconnect();
        } catch (e) {}
        clearInterval(interval);
        clearTimeout(timer);
        if (frame) cancelAnimationFrame(frame);
        for (var i = 0; i < events.length; i++) document.removeEventListener(events[i], probe, true);
        settle(JSON.stringify({ done: done, which: which, ms: performance.now() - t0, error: lastError }));
      }

      function probe() {
        if (finished) return;
        try {
          if (request.finishAnimations) finishAnimations();
          var which = check();
          if (which >= 0) {
            finish(true, which);
            return;
          }
          lastError = null;
        } catch (e) {
          lastError = String((e && e.message) || e);
        }
      }

      try {
        observer = new MutationObserver(probe);
        observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
      } catch (e) {}
      for (var i = 0; i < events.length; i++) document.addEventListener(events[i], probe, true);
      interval = setInterval(probe, request.intervalMs || 20);
      if (document.visibilityState === 'visible') {
        var tick = function () {
          if (finished) return;
          probe();
          frame = requestAnimationFrame(tick);
        };
        frame = requestAnimationFrame(tick);
      }
      timer = setTimeout(function () {
        probe();
        finish(false, -1);
      }, request.sliceMs || 5000);
    });
  }

  function axNodes() {
    var sel = 'a,button,input,select,textarea,summary,[role],[tabindex],h1,h2,h3,h4,label';
    var els = Array.prototype.slice.call(document.querySelectorAll(sel), 0, 500);
    return els.map(function (el) {
      var r = el.getBoundingClientRect();
      var secret = isSecret(el);
      var name = secret ? labelOf(el) || norm(el.getAttribute('placeholder')) : nameOf(el);
      return {
        role: roleOf(el) || el.tagName.toLowerCase(),
        name: clip(name, 120),
        rect: [r.x, r.y, r.width, r.height],
        disabled: !!el.disabled,
        checked: el.checked === undefined ? null : el.checked
      };
    });
  }

  try {
    var op = request.op;
    if (op === 'dom') {
      var els = resolve(request.locator);
      var shown = els.slice(0, request.all ? 200 : 1).map(describe);
      return JSON.stringify({ ok: true, count: els.length, matches: shown });
    }
    if (op === 'caret') return JSON.stringify(caret());
    if (op === 'errors') return JSON.stringify(errors());
    if (op === 'script_policy') return scriptPolicy();
    if (op === 'storage_clear') {
      window.localStorage.clear();
      return JSON.stringify({ ok: true });
    }
    if (op === 'timing') return JSON.stringify(timing());
    if (op === 'storage') {
      var stored = null;
      try {
        stored = window.localStorage.getItem(String(request.key));
      } catch (e) {
        fail('storage_unavailable', String((e && e.message) || e));
      }
      return JSON.stringify({ ok: true, key: String(request.key), value: stored });
    }
    if (op === 'locate') {
      var found = resolve(request.locator);
      if (found.length !== 1) return JSON.stringify({ ok: true, count: found.length });
      var target = found[0];
      target.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      var rect = target.getBoundingClientRect();
      return JSON.stringify({
        ok: true,
        count: 1,
        visible: isVisible(target, rect),
        box: boxOf(rect),
        center: { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 },
        viewport: { width: innerWidth, height: innerHeight }
      });
    }
    if (op === 'wait') return waitFor();
    if (op === 'ax') return JSON.stringify({ ok: true, nodes: axNodes() });
    if (op === 'arm') {
      if (window[NS + 'EvH']) removeEventListener(window[NS + 'EvT'], window[NS + 'EvH'], true);
      window[NS + 'EvN'] = 0;
      window[NS + 'EvT'] = String(request.event);
      window[NS + 'EvH'] = function () {
        window[NS + 'EvN']++;
      };
      addEventListener(window[NS + 'EvT'], window[NS + 'EvH'], true);
      return JSON.stringify({ ok: true });
    }
    if (op === 'disarm') {
      if (window[NS + 'EvH']) {
        removeEventListener(window[NS + 'EvT'], window[NS + 'EvH'], true);
        window[NS + 'EvH'] = null;
      }
      return JSON.stringify({ ok: true });
    }
    if (op === 'mask_hide') {
      try {
        finishAnimations();
      } catch (e) {}
      var hidden = Array.prototype.slice.call(document.querySelectorAll(String(request.selectors)));
      window[NS + 'Masked'] = hidden.map(function (el) {
        return [el, el.style.getPropertyValue('visibility'), el.style.getPropertyPriority('visibility')];
      });
      for (var i = 0; i < hidden.length; i++) hidden[i].style.setProperty('visibility', 'hidden', 'important');
      return JSON.stringify(String(hidden.length));
    }
    if (op === 'mask_restore') {
      var saved = window[NS + 'Masked'] || [];
      for (var j = 0; j < saved.length; j++) {
        if (saved[j][1]) saved[j][0].style.setProperty('visibility', saved[j][1], saved[j][2]);
        else saved[j][0].style.removeProperty('visibility');
      }
      window[NS + 'Masked'] = [];
      return JSON.stringify(true);
    }
    fail('bad_request', 'unknown probe op ' + op);
    return '';
  } catch (e) {
    var code = (e && e.rkCode) || (e && e.name === 'SyntaxError' ? 'bad_selector' : 'probe_error');
    return JSON.stringify({ error: { code: code, message: String((e && e.message) || e) } });
  }
})
