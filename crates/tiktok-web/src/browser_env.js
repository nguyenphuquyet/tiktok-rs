/* Minimal browser environment for executing TikTok's public webmssdk.js in QuickJS.
 *
 * This file is embedded into `tiktok-web` and evaluated before the page script.
 * Native callbacks installed by Rust:
 *   __native_xhr(method, url, headersJson, body) -> JSON response
 *   __native_fetch(url, method, headersJson, body) -> JSON response
 *
 * Only browser APIs observed as required by webmssdk.js are implemented. The
 * environment keeps cookies and storage in memory for one signing context.
 */
(function () {
  var g = globalThis;
  var cfg = {};
  try { cfg = JSON.parse(g.__BROWSER_CONFIG || '{}'); } catch (e) { cfg = {}; }

  var userAgent = String(cfg.userAgent || 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36');
  var pageUrl = String(cfg.url || 'https://www.tiktok.com/foryou');
  var cookieJar = [];

  function cookieNameValue(pair) {
    var first = String(pair).split(';')[0];
    var idx = first.indexOf('=');
    if (idx <= 0) return null;
    var name = first.slice(0, idx).trim();
    var value = first.slice(idx + 1).trim();
    if (!name) return null;
    return [name, value];
  }

  function cookieIndexOf(name) {
    for (var i = 0; i < cookieJar.length; i++) {
      var nv = cookieNameValue(cookieJar[i]);
      if (nv && nv[0] === name) return i;
    }
    return -1;
  }

  function cookieRemove(name) {
    var idx = cookieIndexOf(name);
    if (idx >= 0) cookieJar.splice(idx, 1);
  }

  function cookieSet(name, value) {
    var idx = cookieIndexOf(name);
    var entry = name + '=' + value;
    if (idx >= 0) cookieJar[idx] = entry;
    else cookieJar.push(entry);
  }

  function cookieGet(name) {
    var idx = cookieIndexOf(name);
    if (idx < 0) return null;
    var nv = cookieNameValue(cookieJar[idx]);
    return nv ? nv[1] : null;
  }

  function applyCookieHeader(header) {
    var text = String(header);
    var lower = text.toLowerCase();
    var first = text.split(';')[0];
    var nv = cookieNameValue(first);
    if (!nv) return;
    if (lower.indexOf('expires=') >= 0 && /(1970|1999|2000|2010)/.test(lower)) {
      cookieRemove(nv[0]);
      return;
    }
    cookieSet(nv[0], nv[1]);
  }

  function seedCookieString(raw) {
    var parts = String(raw || '').split(';');
    for (var i = 0; i < parts.length; i++) {
      var nv = cookieNameValue(parts[i]);
      if (nv) cookieSet(nv[0], nv[1]);
    }
  }

  seedCookieString(cfg.cookie || '');
  if (cfg.csrfToken) seedCookieString('tt_csrf_token=' + String(cfg.csrfToken));
  if (cfg.ttwid) seedCookieString('ttwid=' + String(cfg.ttwid));

  function makeStorage(name) {
    var data = {};
    var api = {
      getItem: function (k) {
        k = String(k);
        return Object.prototype.hasOwnProperty.call(data, k) ? data[k] : null;
      },
      setItem: function (k, v) {
        data[String(k)] = String(v);
      },
      removeItem: function (k) {
        delete data[String(k)];
      },
      clear: function () {
        for (var k in data) {
          if (Object.prototype.hasOwnProperty.call(data, k)) delete data[k];
        }
      },
      key: function (i) {
        var keys = Object.keys(data);
        return i >= 0 && i < keys.length ? keys[i] : null;
      }
    };
    Object.defineProperty(api, 'length', {
      get: function () { return Object.keys(data).length; }
    });
    return api;
  }

  var localStorage = makeStorage('localStorage');
  var sessionStorage = makeStorage('sessionStorage');

  if (cfg.msToken) {
    seedCookieString('msToken=' + String(cfg.msToken));
    localStorage.setItem('msToken', cfg.msToken);
    localStorage.setItem('xmst', cfg.msToken);
    sessionStorage.setItem('msToken', cfg.msToken);
  }

  function makeElement(tag) {
    return {
      tagName: String(tag).toUpperCase(),
      style: {},
      setAttribute: function () {},
      getAttribute: function () { return null; },
      appendChild: function () {},
      removeChild: function () {},
      addEventListener: function () {},
      removeEventListener: function () {},
      getContext: function () { return null; },
      getBoundingClientRect: function () { return { top: 0, left: 0, width: 0, height: 0 }; }
    };
  }

  var document = {
    readyState: 'complete',
    referrer: 'https://www.tiktok.com/foryou',
    title: 'TikTok - Make Your Day',
    domain: 'www.tiktok.com',
    URL: pageUrl,
    visibilityState: 'visible',
    hidden: false,
    characterSet: 'UTF-8',
    contentType: 'text/html',
    documentElement: {
      clientWidth: 1920,
      clientHeight: 1080,
      style: {},
      appendChild: function () {},
      removeChild: function () {},
      getAttribute: function () { return null; },
      setAttribute: function () {}
    },
    body: {
      appendChild: function () {},
      removeChild: function () {},
      style: {},
      clientWidth: 1920,
      clientHeight: 1080
    },
    head: { appendChild: function () {}, removeChild: function () {} },
    createElement: makeElement,
    getElementById: function () { return null; },
    getElementsByTagName: function () { return []; },
    getElementsByClassName: function () { return []; },
    querySelector: function () { return null; },
    querySelectorAll: function () { return []; },
    addEventListener: function () {},
    removeEventListener: function () {},
    createEvent: function () {
      return { initEvent: function () {}, initCustomEvent: function () {} };
    },
    dispatchEvent: function () { return true; }
  };

  Object.defineProperty(document, 'cookie', {
    configurable: true,
    enumerable: true,
    get: function () {
      var out = [];
      for (var i = 0; i < cookieJar.length; i++) out.push(cookieJar[i]);
      return out.join('; ');
    },
    set: function (value) {
      applyCookieHeader(value);
    }
  });

  g.__browserCookie = function (name) { return cookieGet(name); };

  var loc = {
    href: pageUrl,
    origin: 'https://www.tiktok.com',
    protocol: 'https:',
    host: 'www.tiktok.com',
    hostname: 'www.tiktok.com',
    port: '',
    pathname: '/foryou',
    search: '',
    hash: '',
    ancestorOrigins: [],
    toString: function () { return this.href; }
  };

  var navigator = {
    userAgent: userAgent,
    language: 'en-US',
    languages: ['en-US', 'en'],
    platform: 'Win32',
    webdriver: false,
    hardwareConcurrency: 8,
    deviceMemory: 8,
    maxTouchPoints: 0,
    vendor: 'Google Inc.',
    vendorSub: '',
    productSub: '20030107',
    plugins: [],
    mimeTypes: [],
    cookieEnabled: true,
    onLine: true,
    appName: 'Netscape',
    appVersion: '5.0 (Windows NT 10.0; Win64; x64)',
    appCodeName: 'Mozilla',
    doNotTrack: null,
    connection: { effectiveType: '4g', rtt: 50, downlink: 10, saveData: false },
    getBattery: function () {
      return {
        then: function (cb) {
          try { cb({ charging: true, chargingTime: 0, dischargingTime: Infinity, level: 1 }); } catch (e) {}
        },
        catch: function () {}
      };
    }
  };

  var screen = {
    width: 1920,
    height: 1080,
    availWidth: 1920,
    availHeight: 1040,
    colorDepth: 24,
    pixelDepth: 24,
    availLeft: 0,
    availTop: 0,
    orientation: { type: 'landscape-primary', angle: 0 }
  };

  var history = {
    length: 1,
    state: null,
    pushState: function () {},
    replaceState: function () {},
    back: function () {},
    forward: function () {},
    go: function () {}
  };

  var performance = {
    now: function () { return Date.now() % 100000; },
    timing: {
      navigationStart: Date.now() - 1000,
      loadEventEnd: Date.now(),
      domContentLoadedEventEnd: Date.now() - 500,
      responseStart: Date.now() - 900,
      responseEnd: Date.now() - 800
    },
    memory: {
      jsHeapSizeLimit: 4294705152,
      totalJSHeapSize: 30000000,
      usedJSHeapSize: 20000000
    },
    getEntriesByType: function () { return []; },
    getEntries: function () { return []; },
    mark: function () {},
    measure: function () {}
  };

  var crypto = {
    getRandomValues: function (arr) {
      for (var i = 0; i < arr.length; i++) arr[i] = Math.floor(Math.random() * 256);
      return arr;
    },
    randomUUID: function () {
      function hex(n) {
        var s = '';
        for (var i = 0; i < n; i++) s += Math.floor(Math.random() * 16).toString(16);
        return s;
      }
      return hex(8) + '-' + hex(4) + '-4' + hex(3) + '-8' + hex(3) + '-' + hex(12);
    },
    subtle: {}
  };

  // Base64 for binary strings.
  var B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  function atob(input) {
    var s = String(input).replace(/[\t\n\f\r ]/g, '');
    var out = '';
    var buffer = 0;
    var bits = 0;
    for (var i = 0; i < s.length; i++) {
      var ch = s.charAt(i);
      if (ch === '=') break;
      var idx = B64.indexOf(ch);
      if (idx < 0) throw new Error('invalid base64');
      buffer = (buffer << 6) | idx;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out += String.fromCharCode((buffer >> bits) & 255);
      }
    }
    return out;
  }
  function btoa(input) {
    var s = String(input);
    var out = '';
    for (var i = 0; i < s.length; i += 3) {
      var a = s.charCodeAt(i) & 255;
      var b = i + 1 < s.length ? s.charCodeAt(i + 1) & 255 : 0;
      var c = i + 2 < s.length ? s.charCodeAt(i + 2) & 255 : 0;
      var triple = (a << 16) | (b << 8) | c;
      out += B64.charAt((triple >> 18) & 63);
      out += B64.charAt((triple >> 12) & 63);
      out += i + 1 < s.length ? B64.charAt((triple >> 6) & 63) : '=';
      out += i + 2 < s.length ? B64.charAt(triple & 63) : '=';
    }
    return out;
  }

  function utf8Encode(str) {
    var s = String(str);
    var out = [];
    for (var i = 0; i < s.length; i++) {
      var code = s.charCodeAt(i);
      if (code >= 0xD800 && code <= 0xDBFF && i + 1 < s.length) {
        var next = s.charCodeAt(i + 1);
        if (next >= 0xDC00 && next <= 0xDFFF) {
          code = 0x10000 + ((code - 0xD800) << 10) + (next - 0xDC00);
          i++;
        }
      }
      if (code < 0x80) out.push(code);
      else if (code < 0x800) out.push(0xC0 | (code >> 6), 0x80 | (code & 63));
      else if (code < 0x10000) out.push(0xE0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
      else out.push(0xF0 | (code >> 18), 0x80 | ((code >> 12) & 63), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    }
    var bytes = new Uint8Array(out.length);
    for (var j = 0; j < out.length; j++) bytes[j] = out[j];
    return bytes;
  }

  function utf8Decode(input) {
    var bytes;
    if (input && input.buffer) bytes = new Uint8Array(input.buffer, input.byteOffset || 0, input.byteLength);
    else bytes = new Uint8Array(input || []);
    var out = '';
    var i = 0;
    while (i < bytes.length) {
      var b0 = bytes[i++];
      var code;
      if (b0 < 0x80) code = b0;
      else if ((b0 & 0xE0) === 0xC0 && i < bytes.length) {
        code = ((b0 & 31) << 6) | (bytes[i++] & 63);
      } else if ((b0 & 0xF0) === 0xE0 && i + 1 < bytes.length) {
        code = ((b0 & 15) << 12) | ((bytes[i++] & 63) << 6) | (bytes[i++] & 63);
      } else if ((b0 & 0xF8) === 0xF0 && i + 2 < bytes.length) {
        code = ((b0 & 7) << 18) | ((bytes[i++] & 63) << 12) | ((bytes[i++] & 63) << 6) | (bytes[i++] & 63);
      } else code = 0xFFFD;
      if (code > 0xFFFF) {
        code -= 0x10000;
        out += String.fromCharCode(0xD800 + (code >> 10), 0xDC00 + (code & 1023));
      } else {
        out += String.fromCharCode(code);
      }
    }
    return out;
  }

  function TextEncoder() {}
  TextEncoder.prototype.encoding = 'utf-8';
  TextEncoder.prototype.encode = function (str) { return utf8Encode(str); };

  function TextDecoder(label) { this.encoding = String(label || 'utf-8').toLowerCase(); }
  TextDecoder.prototype.decode = function (bytes) { return utf8Decode(bytes); };

  var timers = [];
  var nextTimerId = 1;

  function setTimeout(fn, delay) {
    var args = Array.prototype.slice.call(arguments, 2);
    var id = nextTimerId++;
    timers.push({ id: id, fn: fn, args: args, delay: Number(delay) || 0, due: Date.now() + (Number(delay) || 0), interval: false });
    return id;
  }
  function clearTimeout(id) {
    for (var i = timers.length - 1; i >= 0; i--) {
      if (timers[i].id === id) { timers.splice(i, 1); break; }
    }
  }
  function setInterval(fn, delay) {
    var args = Array.prototype.slice.call(arguments, 2);
    var id = nextTimerId++;
    timers.push({ id: id, fn: fn, args: args, delay: Number(delay) || 0, due: Date.now() + (Number(delay) || 0), interval: true });
    return id;
  }
  function clearInterval(id) { clearTimeout(id); }
  function requestAnimationFrame(fn) { return setTimeout(fn, 16); }
  function cancelAnimationFrame(id) { clearTimeout(id); }

  g.__run_next_timer = function () {
    if (!timers.length) return false;
    timers.sort(function (a, b) { return a.due - b.due || a.id - b.id; });
    var t = timers.shift();
    // Do not fast-forward very distant heartbeat timers.
    if (t.due - Date.now() > 7000) {
      timers.push(t);
      return false;
    }
    if (typeof t.fn === 'function') {
      try { t.fn.apply(g, t.args); } catch (e) {}
    }
    if (t.interval) {
      t.due = Date.now() + t.delay;
      timers.push(t);
    }
    return true;
  };

  function dispatchXhr(xhr, type) {
    var ev = { type: type, target: xhr, currentTarget: xhr };
    var prop = xhr['on' + type];
    if (typeof prop === 'function') {
      try { prop.call(xhr, ev); } catch (e) {}
    }
    var list = xhr._listeners[type] || [];
    for (var i = 0; i < list.length; i++) {
      try { list[i].call(xhr, ev); } catch (e) {}
    }
  }

  function XMLHttpRequest() {
    this.readyState = 0;
    this.status = 0;
    this.statusText = '';
    this.responseText = '';
    this.response = '';
    this._headers = {};
    this._listeners = {};
    this._respHeaders = {};
    this.onreadystatechange = null;
    this.onload = null;
    this.onerror = null;
    this.onabort = null;
    this.ontimeout = null;
    this.onprogress = null;
    this.upload = { addEventListener: function () {}, removeEventListener: function () {} };
    this.withCredentials = false;
    this.responseType = '';
    this.timeout = 0;
  }

  XMLHttpRequest.prototype.open = function (method, url) {
    this._method = String(method || 'GET').toUpperCase();
    this._url = String(url || '');
    this.readyState = 1;
  };

  XMLHttpRequest.prototype.setRequestHeader = function (k, v) {
    this._headers[String(k)] = String(v);
  };

  XMLHttpRequest.prototype.send = function (body) {
    var method = this._method || 'GET';
    var url = this._url || '';
    var headers = {
      'User-Agent': userAgent,
      'Accept': '*/*',
      'Accept-Language': 'en-US,en;q=0.9',
      'Origin': 'https://www.tiktok.com',
      'Referer': 'https://www.tiktok.com/',
      'sec-ch-ua': '"Not?A_Brand";v="24", "Chromium";v="131"',
      'sec-ch-ua-mobile': '?0',
      'sec-ch-ua-platform': '"Windows"',
      'sec-fetch-dest': 'empty',
      'sec-fetch-mode': 'cors',
      'sec-fetch-site': 'same-site'
    };
    for (var k in this._headers) {
      if (Object.prototype.hasOwnProperty.call(this._headers, k)) headers[k] = String(this._headers[k]);
    }
    var currentCookie = document.cookie;
    if (currentCookie && !headers['Cookie'] && !headers['cookie']) headers['Cookie'] = currentCookie;
    var payload = (body === undefined || body === null) ? '' : String(body);
    var resultText;
    try {
      resultText = g.__native_xhr(method, url, JSON.stringify(headers), payload);
    } catch (e) {
      resultText = '{"error":"native bridge failed"}';
    }
    var res = {};
    try { res = JSON.parse(String(resultText || '{}')); } catch (e) { res = { error: 'invalid bridge response' }; }
    if (res && Array.isArray(res.setCookies)) {
      for (var c = 0; c < res.setCookies.length; c++) applyCookieHeader(res.setCookies[c]);
    }
    if (res && res.error) {
      this.status = 0;
      this.statusText = '';
      this.responseText = '';
      this.response = '';
      this.readyState = 4;
      dispatchXhr(this, 'readystatechange');
      dispatchXhr(this, 'error');
      dispatchXhr(this, 'loadend');
      return;
    }
    this.status = Number(res.status) || 0;
    this.statusText = String(res.statusText || '');
    this._respHeaders = res.headers || {};
    this.responseText = String(res.text || '');
    this.response = this.responseText;
    this.readyState = 4;
    dispatchXhr(this, 'readystatechange');
    dispatchXhr(this, 'load');
    dispatchXhr(this, 'loadend');
  };

  XMLHttpRequest.prototype.addEventListener = function (type, fn) {
    (this._listeners[type] = this._listeners[type] || []).push(fn);
  };
  XMLHttpRequest.prototype.removeEventListener = function (type, fn) {
    var list = this._listeners[type];
    if (!list) return;
    this._listeners[type] = list.filter(function (f) { return f !== fn; });
  };
  XMLHttpRequest.prototype.abort = function () {};
  XMLHttpRequest.prototype.getAllResponseHeaders = function () {
    var out = [];
    for (var k in this._respHeaders) {
      if (Object.prototype.hasOwnProperty.call(this._respHeaders, k)) out.push(k + ': ' + this._respHeaders[k]);
    }
    return out.join('\r\n');
  };
  XMLHttpRequest.prototype.getResponseHeader = function (k) {
    var key = String(k).toLowerCase();
    var v = this._respHeaders[key];
    if (v === undefined) {
      for (var name in this._respHeaders) {
        if (Object.prototype.hasOwnProperty.call(this._respHeaders, name) && name.toLowerCase() === key) return this._respHeaders[name];
      }
      return null;
    }
    return v;
  };

  function Headers(init) {
    this._h = {};
    if (init) {
      if (init instanceof Headers) {
        for (var k0 in init._h) this._h[k0] = init._h[k0];
      } else if (Array.isArray(init)) {
        for (var i = 0; i < init.length; i++) this._h[String(init[i][0]).toLowerCase()] = String(init[i][1]);
      } else {
        for (var k in init) {
          if (Object.prototype.hasOwnProperty.call(init, k)) this._h[String(k).toLowerCase()] = String(init[k]);
        }
      }
    }
    var self = this;
    this.get = function (k) { var key = String(k).toLowerCase(); return Object.prototype.hasOwnProperty.call(self._h, key) ? self._h[key] : null; };
    this.set = function (k, v) { self._h[String(k).toLowerCase()] = String(v); };
    this.has = function (k) { return Object.prototype.hasOwnProperty.call(self._h, String(k).toLowerCase()); };
    this.append = function (k, v) {
      var key = String(k).toLowerCase();
      self._h[key] = Object.prototype.hasOwnProperty.call(self._h, key) ? self._h[key] + ', ' + String(v) : String(v);
    };
    this.delete = function (k) { delete self._h[String(k).toLowerCase()]; };
    this.forEach = function (cb) {
      for (var kk in self._h) {
        if (Object.prototype.hasOwnProperty.call(self._h, kk)) cb(self._h[kk], kk, self);
      }
    };
  }

  function Request(input, init) {
    this.url = typeof input === 'string' ? input : ((input && input.url) || '');
    this.method = String((init && init.method) || (input && input.method) || 'GET').toUpperCase();
    this.headers = new Headers(init && init.headers);
    this.body = init && init.body !== undefined ? init.body : (input && input.body);
    this.credentials = (init && init.credentials) || 'same-origin';
    this.mode = 'cors';
    this.cache = 'default';
    this.redirect = 'follow';
    this.referrer = 'about:client';
    this.referrerPolicy = '';
    this.integrity = '';
    this.keepalive = false;
    this.signal = null;
    this.destination = '';
    var self = this;
    this.clone = function () { return new Request(self.url, { method: self.method, headers: self.headers, body: self.body }); };
  }

  function Response(body, init) {
    this.body = body;
    this.status = (init && init.status) || 200;
    this.ok = this.status >= 200 && this.status < 300;
    this.statusText = 'OK';
    this.headers = new Headers(init && init.headers);
    this.url = '';
    this.type = 'basic';
    this.redirected = false;
    this._text = typeof body === 'string' ? body : '';
    var self = this;
    this.json = function () { return Promise.resolve(JSON.parse(self._text || '{}')); };
    this.text = function () { return Promise.resolve(self._text); };
    this.arrayBuffer = function () { return Promise.resolve(new ArrayBuffer(0)); };
    this.blob = function () { return Promise.resolve({}); };
    this.clone = function () { return self; };
  }

  function AbortController() {
    this.signal = { aborted: false, addEventListener: function () {}, removeEventListener: function () {}, reason: null, onabort: null };
    var signal = this.signal;
    this.abort = function () { signal.aborted = true; };
  }
  function Blob() { this.size = 0; this.type = ''; }
  function FormData() {
    this._d = [];
    this.append = function (k, v) { this._d.push([k, v]); };
    this.set = function (k, v) { this._d.push([k, v]); };
    this.get = function () { return null; };
    this.has = function () { return false; };
    this.delete = function () {};
  }
  function Image() {
    this.width = 0;
    this.height = 0;
    this.src = '';
    this.addEventListener = function () {};
  }
  function WebSocket() { this.addEventListener = function () {}; }
  function Event(type) { this.type = type; }

  function normalizeHeadersObject(raw) {
    var out = {};
    if (!raw) return out;
    if (raw instanceof Headers) {
      for (var k0 in raw._h) out[k0] = raw._h[k0];
      return out;
    }
    if (Array.isArray(raw)) {
      for (var i = 0; i < raw.length; i++) out[String(raw[i][0]).toLowerCase()] = String(raw[i][1]);
      return out;
    }
    for (var k in raw) {
      if (Object.prototype.hasOwnProperty.call(raw, k)) out[String(k).toLowerCase()] = String(raw[k]);
    }
    return out;
  }

  function nativeFetch(input, init) {
    var url = typeof input === 'string' ? input : ((input && input.url) || '');
    var method = String((init && init.method) || (input && input.method) || 'GET').toUpperCase();
    var headers = normalizeHeadersObject(init && init.headers);
    var body = init && init.body !== undefined ? init.body : (input && input.body);
    var payload = body === undefined || body === null ? '' : String(body);
    var responseText;
    try {
      responseText = g.__native_fetch(String(url), method, JSON.stringify(headers), payload);
    } catch (e) {
      responseText = '{"error":"native fetch failed"}';
    }
    var res = {};
    try { res = JSON.parse(String(responseText || '{}')); } catch (e) { res = { error: 'invalid bridge response' }; }
    if (res && Array.isArray(res.setCookies)) {
      for (var c = 0; c < res.setCookies.length; c++) applyCookieHeader(res.setCookies[c]);
    }
    if (res && res.error) {
      return Promise.reject(new Error(String(res.error)));
    }
    return Promise.resolve(new Response(String(res.body || ''), {
      status: Number(res.status) || 200,
      headers: res.headers || { 'content-type': 'application/json' }
    }));
  }

  g.window = g;
  g.self = g;
  g.top = g;
  g.parent = g;
  g.frames = g;
  g.opener = null;
  g.document = document;
  g.location = loc;
  g.navigator = navigator;
  g.screen = screen;
  g.history = history;
  g.localStorage = localStorage;
  g.sessionStorage = sessionStorage;
  g.performance = performance;
  g.crypto = crypto;
  g.setTimeout = setTimeout;
  g.clearTimeout = clearTimeout;
  g.setInterval = setInterval;
  g.clearInterval = clearInterval;
  g.requestAnimationFrame = requestAnimationFrame;
  g.cancelAnimationFrame = cancelAnimationFrame;
  g.XMLHttpRequest = XMLHttpRequest;
  g.fetch = nativeFetch;
  g.__browserFetch = nativeFetch;
  g.Image = Image;
  g.WebSocket = WebSocket;
  g.Headers = Headers;
  g.Request = Request;
  g.Response = Response;
  g.AbortController = AbortController;
  g.Blob = Blob;
  g.FormData = FormData;
  g.Event = Event;
  g.CustomEvent = Event;
  g.atob = atob;
  g.btoa = btoa;
  g.TextEncoder = TextEncoder;
  g.TextDecoder = TextDecoder;
  g.console = { log: function () {}, warn: function () {}, error: function () {}, info: function () {}, debug: function () {} };
  g.innerWidth = 1920;
  g.innerHeight = 1080;
  g.outerWidth = 1920;
  g.outerHeight = 1080;
  g.devicePixelRatio = 1;
  g.scrollX = 0;
  g.scrollY = 0;
  g.pageXOffset = 0;
  g.pageYOffset = 0;
  g.screenX = 0;
  g.screenY = 0;
  g.screenLeft = 0;
  g.screenTop = 0;
  g.name = '';
  g.status = '';
  g.closed = false;
  g.length = 0;
  g.addEventListener = function () {};
  g.removeEventListener = function () {};
  g.dispatchEvent = function () { return true; };
  g.chrome = { runtime: {}, loadTimes: function () { return {}; }, csi: function () { return {}; }, app: {} };
  g.process = undefined;

  // Minimal URLSearchParams/URL shims for scripts that inspect them.
  function URLSearchParams(init) {
    this._pairs = [];
    if (typeof init === 'string') {
      var s = init.charAt(0) === '?' ? init.slice(1) : init;
      if (s) {
        var parts = s.split('&');
        for (var i = 0; i < parts.length; i++) {
          if (!parts[i]) continue;
          var eq = parts[i].indexOf('=');
          var rawK = eq < 0 ? parts[i] : parts[i].slice(0, eq);
          var rawV = eq < 0 ? '' : parts[i].slice(eq + 1);
          this._pairs.push([decodeURIComponent(rawK.replace(/\+/g, ' ')), decodeURIComponent(rawV.replace(/\+/g, ' '))]);
        }
      }
    } else if (init && typeof init === 'object') {
      if (Array.isArray(init)) {
        for (var j = 0; j < init.length; j++) this._pairs.push([String(init[j][0]), String(init[j][1])]);
      } else {
        for (var k in init) {
          if (Object.prototype.hasOwnProperty.call(init, k)) this._pairs.push([String(k), String(init[k])]);
        }
      }
    }
  }
  URLSearchParams.prototype.append = function (k, v) { this._pairs.push([String(k), String(v)]); };
  URLSearchParams.prototype.set = function (k, v) {
    k = String(k);
    this._pairs = this._pairs.filter(function (p) { return p[0] !== k; });
    this._pairs.push([k, String(v)]);
  };
  URLSearchParams.prototype.get = function (k) {
    k = String(k);
    for (var i = 0; i < this._pairs.length; i++) if (this._pairs[i][0] === k) return this._pairs[i][1];
    return null;
  };
  URLSearchParams.prototype.has = function (k) { return this.get(k) !== null; };
  URLSearchParams.prototype.delete = function (k) {
    k = String(k);
    this._pairs = this._pairs.filter(function (p) { return p[0] !== k; });
  };
  URLSearchParams.prototype.toString = function () {
    var out = [];
    for (var i = 0; i < this._pairs.length; i++) {
      out.push(encodeURIComponent(this._pairs[i][0]).replace(/%20/g, '+') + '=' + encodeURIComponent(this._pairs[i][1]).replace(/%20/g, '+'));
    }
    return out.join('&');
  };
  function URL(input, base) {
    var text = String(input);
    if (base && !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(text)) {
      var b = String(base);
      var originMatch = b.match(/^([a-zA-Z][a-zA-Z0-9+.-]*:\/\/[^\/?#]+)/);
      if (originMatch) {
        if (text.charAt(0) === '/') text = originMatch[1] + text;
        else {
          var dir = b.slice(0, b.lastIndexOf('/') + 1);
          text = dir + text;
        }
      }
    }
    var m = text.match(/^([a-zA-Z][a-zA-Z0-9+.-]*):\/\/([^\/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/);
    this.href = text;
    this.protocol = m ? m[1] + ':' : '';
    this.host = m ? m[2] : '';
    this.hostname = this.host.replace(/:\d+$/, '');
    this.port = (this.host.match(/:(\d+)$/) || ['', ''])[1];
    this.pathname = m ? (m[3] || '/') : '';
    this.search = m && m[4] ? m[4] : '';
    this.hash = m && m[5] ? m[5] : '';
    this.origin = this.protocol + '//' + this.host;
    this.searchParams = new URLSearchParams(this.search);
  }
  URL.prototype.toString = function () { return this.href; };
  g.URL = URL;
  g.URLSearchParams = URLSearchParams;
})();
