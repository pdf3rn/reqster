// `pm` API for pre-request and test scripts.
// Takes its data from the __INPUT global and leaves the result with __finish().
var __in = JSON.parse(__INPUT);
var __out = { tests: [], changes: [], logs: [], headerOps: [], url: null, method: null };

function __str(v) {
  if (typeof v === 'string') return v;
  if (v === undefined || v === null) return '';
  if (typeof v === 'object') { try { return JSON.stringify(v); } catch (e) { return String(v); } }
  return String(v);
}
function __fmt(v) {
  if (typeof v === 'string') return "'" + v + "'";
  if (v === undefined) return 'undefined';
  if (typeof v === 'function') return '[Function]';
  if (v instanceof RegExp) return String(v);
  try { var s = JSON.stringify(v); return s === undefined ? String(v) : (s.length > 60 ? s.slice(0, 60) + '…' : s); }
  catch (e) { return String(v); }
}
function __deepEq(a, b) {
  if (a === b) return true;
  if (typeof a === 'number' && typeof b === 'number') return a !== a && b !== b;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  var ka = Object.keys(a), kb = Object.keys(b);
  if (ka.length !== kb.length) return false;
  for (var i = 0; i < ka.length; i++) {
    if (!Object.prototype.hasOwnProperty.call(b, ka[i]) || !__deepEq(a[ka[i]], b[ka[i]])) return false;
  }
  return true;
}
function __type(v) {
  if (v === null) return 'null';
  if (Array.isArray(v)) return 'array';
  if (v instanceof RegExp) return 'regexp';
  if (v instanceof Date) return 'date';
  return typeof v;
}

// ---------- console ----------
function __log(level) {
  return function () {
    var parts = [];
    for (var i = 0; i < arguments.length; i++) {
      var a = arguments[i];
      parts.push(typeof a === 'string' ? a : __fmt(a));
    }
    __out.logs.push({ level: level, text: parts.join(' ') });
  };
}
var console = { log: __log('log'), info: __log('info'), warn: __log('warn'), error: __log('error'), debug: __log('log') };

// ---------- variables ----------
function VarStore(scope, values, enabled) {
  this._scope = scope;
  this._v = {};
  this._enabled = enabled;
  var self = this;
  (values || []).forEach(function (p) { self._v[p[0]] = p[1]; });
}
VarStore.prototype.get = function (k) { return Object.prototype.hasOwnProperty.call(this._v, k) ? this._v[k] : undefined; };
VarStore.prototype.has = function (k) { return Object.prototype.hasOwnProperty.call(this._v, k); };
VarStore.prototype.set = function (k, v) {
  k = String(k);
  var s = __str(v);
  this._v[k] = s;
  __out.changes.push({ scope: this._scope, key: k, value: s });
};
VarStore.prototype.unset = function (k) {
  k = String(k);
  delete this._v[k];
  __out.changes.push({ scope: this._scope, key: k, value: null });
};
VarStore.prototype.clear = function () {
  var self = this;
  Object.keys(this._v).forEach(function (k) { self.unset(k); });
};
VarStore.prototype.toObject = function () { return Object.assign({}, this._v); };
VarStore.prototype.replaceIn = function (s) { return pm.variables.replaceIn(s); };

var __globals = new VarStore('globals', __in.globals, true);
var __collection = new VarStore('collection', __in.collection, true);
var __environment = new VarStore('environment', __in.environment, __in.hasEnvironment);
var __locals = new VarStore('local', __in.locals, true);
var __data = new VarStore('data', __in.data, true);
__data.set = __data.unset = __data.clear = function () { throw new Error('pm.iterationData is read only'); };

var __variables = {
  get: function (k) {
    var stores = [__locals, __data, __environment, __collection, __globals];
    for (var i = 0; i < stores.length; i++) if (stores[i].has(k)) return stores[i].get(k);
    return undefined;
  },
  has: function (k) { return this.get(k) !== undefined; },
  set: function (k, v) { __locals.set(k, v); },
  unset: function (k) { __locals.unset(k); },
  toObject: function () {
    return Object.assign({}, __globals.toObject(), __collection.toObject(), __environment.toObject(), __data.toObject(), __locals.toObject());
  },
  replaceIn: function (s) {
    var self = this;
    return String(s).replace(/\{\{\s*([^{}]+?)\s*\}\}/g, function (m, name) {
      var v = self.get(name);
      return v === undefined ? m : v;
    });
  }
};

// ---------- headers ----------
function HeaderList(pairs, mutable) {
  this._h = (pairs || []).map(function (p) { return { key: p[0], value: p[1] }; });
  this._mutable = mutable;
}
HeaderList.prototype._find = function (name) {
  var n = String(name).toLowerCase();
  for (var i = 0; i < this._h.length; i++) if (this._h[i].key.toLowerCase() === n) return this._h[i];
  return undefined;
};
HeaderList.prototype.get = function (name) { var h = this._find(name); return h ? h.value : undefined; };
HeaderList.prototype.has = function (name, value) {
  var h = this._find(name);
  if (!h) return false;
  return value === undefined ? true : h.value === String(value);
};
HeaderList.prototype.toObject = function () {
  var o = {};
  this._h.forEach(function (h) { o[h.key] = h.value; });
  return o;
};
HeaderList.prototype.all = function () { return this._h.map(function (h) { return { key: h.key, value: h.value }; }); };
HeaderList.prototype.each = function (fn) { this._h.forEach(function (h) { fn({ key: h.key, value: h.value }); }); };
HeaderList.prototype.count = function () { return this._h.length; };
HeaderList.prototype._norm = function (h, v) {
  if (typeof h === 'string') {
    if (v !== undefined) return { key: h, value: __str(v) };
    var ix = h.indexOf(':');
    return ix < 0 ? { key: h.trim(), value: '' } : { key: h.slice(0, ix).trim(), value: h.slice(ix + 1).trim() };
  }
  return { key: String(h.key), value: __str(h.value) };
};
HeaderList.prototype.add = function (h, v) {
  if (!this._mutable) throw new Error('Response headers cannot be changed');
  var n = this._norm(h, v);
  this._h.push(n);
  __out.headerOps.push({ op: 'add', key: n.key, value: n.value });
};
HeaderList.prototype.upsert = function (h, v) {
  if (!this._mutable) throw new Error('Response headers cannot be changed');
  var n = this._norm(h, v);
  var cur = this._find(n.key);
  if (cur) cur.value = n.value; else this._h.push(n);
  __out.headerOps.push({ op: 'upsert', key: n.key, value: n.value });
};
HeaderList.prototype.remove = function (name) {
  if (!this._mutable) throw new Error('Response headers cannot be changed');
  var key = typeof name === 'string' ? name : name.key;
  var n = String(key).toLowerCase();
  this._h = this._h.filter(function (h) { return h.key.toLowerCase() !== n; });
  __out.headerOps.push({ op: 'remove', key: String(key), value: '' });
};

// ---------- assertions (chai style) ----------
function AssertionError(message) {
  this.name = 'AssertionError';
  this.message = message;
}
AssertionError.prototype = Object.create(Error.prototype);
AssertionError.prototype.constructor = AssertionError;

function Assertion(obj, msg) {
  this._obj = obj;
  this._neg = false;
  this._deep = false;
  this._msg = msg;
}
['to', 'be', 'been', 'is', 'that', 'which', 'and', 'has', 'have', 'with', 'at', 'of', 'same', 'but', 'does', 'still', 'also', 'own', 'any', 'all', 'nested']
  .forEach(function (w) { Object.defineProperty(Assertion.prototype, w, { get: function () { return this; } }); });
Object.defineProperty(Assertion.prototype, 'not', { get: function () { this._neg = !this._neg; return this; } });
Object.defineProperty(Assertion.prototype, 'deep', { get: function () { this._deep = true; return this; } });

Assertion.prototype._assert = function (cond, msg, negMsg) {
  var ok = this._neg ? !cond : !!cond;
  if (!ok) throw new AssertionError((this._msg ? this._msg + ': ' : '') + (this._neg ? negMsg : msg));
  return this;
};
Assertion.prototype._isResp = function () { return this._obj && this._obj.__isResponse === true; };

function __getter(name, fn) { Object.defineProperty(Assertion.prototype, name, { get: fn }); }
__getter('ok', function () {
  if (this._isResp()) {
    var c = this._obj.code;
    return this._assert(c >= 200 && c < 300, 'expected a 2xx status but got ' + c, 'expected a status other than 2xx but got ' + c);
  }
  return this._assert(this._obj, 'expected ' + __fmt(this._obj) + ' to be truthy', 'expected ' + __fmt(this._obj) + ' to be falsy');
});
__getter('success', function () { return this.ok; });
__getter('true', function () { return this._assert(this._obj === true, 'expected true but got ' + __fmt(this._obj), 'expected a value other than true'); });
__getter('false', function () { return this._assert(this._obj === false, 'expected false but got ' + __fmt(this._obj), 'expected a value other than false'); });
__getter('null', function () { return this._assert(this._obj === null, 'expected null but got ' + __fmt(this._obj), 'expected a value other than null'); });
__getter('undefined', function () { return this._assert(this._obj === undefined, 'expected undefined but got ' + __fmt(this._obj), 'expected a value other than undefined'); });
__getter('NaN', function () { return this._assert(this._obj !== this._obj, 'expected NaN', 'expected a value other than NaN'); });
__getter('exist', function () { return this._assert(this._obj !== null && this._obj !== undefined, 'expected a value to exist', 'expected no value but got ' + __fmt(this._obj)); });
__getter('empty', function () {
  var o = this._obj, e;
  if (typeof o === 'string' || Array.isArray(o)) e = o.length === 0;
  else if (o && typeof o === 'object') e = Object.keys(o).length === 0;
  else e = !o;
  return this._assert(e, 'expected ' + __fmt(o) + ' to be empty', 'expected ' + __fmt(o) + ' not to be empty');
});
__getter('json', function () {
  var ok = true;
  try { this._obj.json(); } catch (e) { ok = false; }
  return this._assert(ok, 'expected a valid JSON body', 'expected a body that is not JSON');
});
__getter('withBody', function () {
  var t = this._isResp() ? this._obj.text() : this._obj;
  return this._assert(t && t.length > 0, 'expected a body', 'expected an empty body');
});
function __range(name, lo, hi) {
  __getter(name, function () {
    var c = this._obj.code;
    return this._assert(c >= lo && c <= hi, 'expected a ' + name + ' status but got ' + c, 'expected a status other than ' + name + ' but got ' + c);
  });
}
__range('info', 100, 199);
__range('redirection', 300, 399);
__range('clientError', 400, 499);
__range('serverError', 500, 599);
__range('error', 400, 599);

Assertion.prototype.a = Assertion.prototype.an = function (t) {
  var got = __type(this._obj);
  t = String(t).toLowerCase();
  return this._assert(got === t, 'expected ' + __fmt(this._obj) + ' to be of type ' + t + ' but it is ' + got, 'expected ' + __fmt(this._obj) + ' not to be of type ' + t);
};
Assertion.prototype.equal = Assertion.prototype.equals = Assertion.prototype.eq = function (v) {
  var ok = this._deep ? __deepEq(this._obj, v) : this._obj === v;
  return this._assert(ok, 'expected ' + __fmt(v) + ' but got ' + __fmt(this._obj), 'expected something other than ' + __fmt(v));
};
Assertion.prototype.eql = function (v) {
  return this._assert(__deepEq(this._obj, v), 'expected ' + __fmt(v) + ' but got ' + __fmt(this._obj), 'expected something other than ' + __fmt(v));
};
Assertion.prototype.above = Assertion.prototype.gt = Assertion.prototype.greaterThan = function (n) {
  return this._assert(this._obj > n, 'expected ' + __fmt(this._obj) + ' to be above ' + n, 'expected ' + __fmt(this._obj) + ' not to be above ' + n);
};
Assertion.prototype.below = Assertion.prototype.lt = Assertion.prototype.lessThan = function (n) {
  return this._assert(this._obj < n, 'expected ' + __fmt(this._obj) + ' to be below ' + n, 'expected ' + __fmt(this._obj) + ' not to be below ' + n);
};
Assertion.prototype.least = Assertion.prototype.gte = function (n) {
  return this._assert(this._obj >= n, 'expected ' + __fmt(this._obj) + ' to be at least ' + n, 'expected ' + __fmt(this._obj) + ' to be below ' + n);
};
Assertion.prototype.most = Assertion.prototype.lte = function (n) {
  return this._assert(this._obj <= n, 'expected ' + __fmt(this._obj) + ' to be at most ' + n, 'expected ' + __fmt(this._obj) + ' to be above ' + n);
};
Assertion.prototype.within = function (a, b) {
  return this._assert(this._obj >= a && this._obj <= b, 'expected ' + __fmt(this._obj) + ' to be within ' + a + '..' + b, 'expected ' + __fmt(this._obj) + ' not to be within ' + a + '..' + b);
};
Assertion.prototype.include = Assertion.prototype.includes = Assertion.prototype.contain = Assertion.prototype.contains = function (v) {
  var o = this._obj, ok;
  if (typeof o === 'string') ok = o.indexOf(v) >= 0;
  else if (Array.isArray(o)) {
    var deep = this._deep || (v !== null && typeof v === 'object');
    ok = o.some(function (x) { return deep ? __deepEq(x, v) : x === v; });
  } else if (o && typeof o === 'object' && v && typeof v === 'object') {
    ok = Object.keys(v).every(function (k) { return __deepEq(o[k], v[k]); });
  } else ok = false;
  return this._assert(ok, 'expected ' + __fmt(o) + ' to include ' + __fmt(v), 'expected ' + __fmt(o) + ' not to include ' + __fmt(v));
};
Assertion.prototype.property = function (name, val) {
  var o = this._obj;
  var has = o !== null && o !== undefined && (typeof o === 'object' || typeof o === 'function') ? name in o : (o !== null && o !== undefined && o[name] !== undefined);
  if (val === undefined || !has) {
    this._assert(has, 'expected ' + __fmt(o) + ' to have property ' + __fmt(name), 'expected ' + __fmt(o) + ' not to have property ' + __fmt(name));
  }
  if (val !== undefined && has) {
    var ok = this._deep ? __deepEq(o[name], val) : o[name] === val;
    this._assert(ok, 'expected property ' + __fmt(name) + ' to be ' + __fmt(val) + ' but it is ' + __fmt(o[name]), 'expected property ' + __fmt(name) + ' not to be ' + __fmt(val));
  }
  if (!this._neg && has) this._obj = o[name];
  return this;
};
Assertion.prototype.lengthOf = Assertion.prototype.length = function (n) {
  var o = this._obj;
  var len = o === null || o === undefined ? undefined : (o.length !== undefined ? o.length : (typeof o === 'object' ? Object.keys(o).length : undefined));
  return this._assert(len === n, 'expected length ' + n + ' but it is ' + len, 'expected a length other than ' + n);
};
Assertion.prototype.match = Assertion.prototype.matches = function (re) {
  return this._assert(re.test(String(this._obj)), 'expected ' + __fmt(this._obj) + ' to match ' + re, 'expected ' + __fmt(this._obj) + ' not to match ' + re);
};
Assertion.prototype.string = function (s) {
  return this._assert(String(this._obj).indexOf(s) >= 0, 'expected ' + __fmt(this._obj) + ' to contain ' + __fmt(s), 'expected ' + __fmt(this._obj) + ' not to contain ' + __fmt(s));
};
Assertion.prototype.oneOf = function (list) {
  var o = this._obj;
  var ok = list.some(function (x) { return __deepEq(x, o); });
  return this._assert(ok, 'expected ' + __fmt(o) + ' to be one of ' + __fmt(list), 'expected ' + __fmt(o) + ' not to be one of ' + __fmt(list));
};
Assertion.prototype.keys = Assertion.prototype.key = function () {
  var ks = Array.isArray(arguments[0]) ? arguments[0] : Array.prototype.slice.call(arguments);
  var o = this._obj || {};
  var ok = ks.every(function (k) { return Object.prototype.hasOwnProperty.call(o, k); });
  return this._assert(ok, 'expected ' + __fmt(o) + ' to have keys ' + __fmt(ks), 'expected ' + __fmt(o) + ' not to have keys ' + __fmt(ks));
};
Assertion.prototype.members = function (list) {
  var o = this._obj || [];
  var ok = o.length === list.length && list.every(function (x) { return o.some(function (y) { return __deepEq(x, y); }); });
  return this._assert(ok, 'expected ' + __fmt(o) + ' to have members ' + __fmt(list), 'expected ' + __fmt(o) + ' not to have members ' + __fmt(list));
};
Assertion.prototype.satisfy = Assertion.prototype.satisfies = function (fn) {
  return this._assert(fn(this._obj), 'expected ' + __fmt(this._obj) + ' to satisfy the condition', 'expected ' + __fmt(this._obj) + ' not to satisfy the condition');
};
Assertion.prototype.instanceOf = Assertion.prototype.instanceof = function (C) {
  return this._assert(this._obj instanceof C, 'expected an instance of ' + (C && C.name), 'expected no instance of ' + (C && C.name));
};
Assertion.prototype.status = function (c) {
  var r = this._obj;
  if (typeof c === 'string') {
    return this._assert(r.status === c, 'expected status ' + __fmt(c) + ' but got ' + __fmt(r.status), 'expected a status other than ' + __fmt(c));
  }
  return this._assert(r.code === c, 'expected status ' + c + ' but got ' + r.code, 'expected a status other than ' + c);
};
Assertion.prototype.header = function (name, value) {
  var h = this._obj.headers;
  if (value === undefined) {
    return this._assert(h.has(name), 'expected header ' + __fmt(name), 'expected no header ' + __fmt(name));
  }
  var got = h.get(name);
  return this._assert(got === String(value), 'expected ' + name + ' to be ' + __fmt(String(value)) + ' but it is ' + __fmt(got), 'expected ' + name + ' not to be ' + __fmt(String(value)));
};
Assertion.prototype.body = function (b) {
  var t = this._obj.text();
  if (b === undefined) return this._assert(t.length > 0, 'expected a body', 'expected an empty body');
  if (b instanceof RegExp) return this._assert(b.test(t), 'expected the body to match ' + b, 'expected the body not to match ' + b);
  if (typeof b === 'object') {
    var j; try { j = this._obj.json(); } catch (e) { j = undefined; }
    return this._assert(__deepEq(j, b), 'the JSON body is not the expected one', 'expected a different JSON body');
  }
  return this._assert(t === String(b), 'expected body ' + __fmt(String(b)), 'expected a different body');
};
Assertion.prototype.jsonBody = function (path, value) {
  var j = this._obj.json();
  if (path === undefined) return this._assert(j !== undefined, 'expected a JSON body', 'expected a body that is not JSON');
  var cur = j, found = true;
  String(path).replace(/\[(\d+)\]/g, '.$1').split('.').forEach(function (k) {
    if (!found || k === '') return;
    if (cur !== null && typeof cur === 'object' && k in cur) cur = cur[k]; else found = false;
  });
  if (value === undefined) return this._assert(found, 'expected the JSON to have ' + path, 'expected the JSON not to have ' + path);
  return this._assert(found && __deepEq(cur, value), 'expected ' + path + ' to be ' + __fmt(value) + ' but it is ' + __fmt(found ? cur : undefined), 'expected ' + path + ' not to be ' + __fmt(value));
};
Assertion.prototype.responseTime = function () { return new Assertion(this._obj.responseTime, this._msg); };

function __expect(v, msg) { return new Assertion(v, msg); }
__expect.fail = function (msg) { throw new AssertionError(msg || 'failed'); };

// ---------- request and response ----------
var __req = __in.request;
function Url(raw) { this._raw = raw; }
Url.prototype.toString = function () { return this._raw; };
Url.prototype.update = function (s) { this._raw = String(s); __out.url = this._raw; };
Url.prototype.getHost = function () { var m = /^[a-z]+:\/\/([^\/?#:]+)/i.exec(this._raw); return m ? m[1] : ''; };
Url.prototype.getPath = function () { var m = /^[a-z]+:\/\/[^\/?#]+([^?#]*)/i.exec(this._raw); return m && m[1] ? m[1] : '/'; };

var __request = {
  _url: new Url(__req.url),
  _method: __req.method,
  name: __req.name,
  headers: new HeaderList(__req.headers, __in.phase === 'pre'),
  body: __req.body
};
Object.defineProperty(__request, 'url', {
  get: function () { return this._url; },
  set: function (v) { this._url = new Url(String(v)); __out.url = String(v); }
});
Object.defineProperty(__request, 'method', {
  get: function () { return this._method; },
  set: function (v) { this._method = String(v).toUpperCase(); __out.method = this._method; }
});
if (__request.body && typeof __request.body === 'object') {
  Object.defineProperty(__request.body, 'toString', {
    value: function () {
      if (this.mode === 'raw') return String(this.raw || '');
      if (this.mode === 'graphql') return JSON.stringify(this.graphql || {});
      if (this.mode === 'urlencoded') {
        return (this.urlencoded || []).map(function (p) {
          return encodeURIComponent(p.key) + '=' + encodeURIComponent(p.value);
        }).join('&');
      }
      return '';
    }
  });
}
__request.addHeader = function (h) { this.headers.add(h); };
__request.removeHeader = function (n) { this.headers.remove(n); };

function __makeResponse(__r) {
  var __jsonCache;
  var res = {
    __isResponse: true,
    code: __r.code,
    status: __r.status,
    responseTime: __r.time,
    responseSize: __r.size,
    headers: new HeaderList(__r.headers, false),
    cookies: { get: function (n) { var c = __r.cookies.filter(function (x) { return x[0] === n; })[0]; return c ? c[1] : undefined; },
               has: function (n) { return __r.cookies.some(function (x) { return x[0] === n; }); },
               toObject: function () { var o = {}; __r.cookies.forEach(function (c) { o[c[0]] = c[1]; }); return o; } },
    text: function () { return __r.body; },
    json: function () {
      if (__jsonCache === undefined) {
        try { __jsonCache = JSON.parse(__r.body); }
        catch (e) { throw new Error('JSONError: the response is not valid JSON (' + e.message + ')'); }
      }
      return __jsonCache;
    }
  };
  Object.defineProperty(res, 'to', { get: function () { return new Assertion(res); } });
  return res;
}
var __response = __in.response ? __makeResponse(__in.response) : null;

// pm.sendRequest(url | {url, method, header, body}, callback?)
// Without a callback it returns a promise. {{variables}} are replaced.
function __sendRequest(req, cb) {
  var spec = typeof req === 'string' ? { url: req } : (req || {});
  var rep = function (v) { return pm.variables.replaceIn(String(v)); };
  var url = spec.url;
  if (url && typeof url === 'object' && !(url instanceof Url)) url = url.raw !== undefined ? url.raw : String(url);
  var out = { url: rep(url === undefined ? '' : url), method: String(spec.method || 'GET').toUpperCase(), headers: [], mode: '', raw: '', urlencoded: [] };
  var h = spec.header !== undefined ? spec.header : spec.headers;
  if (h instanceof HeaderList) h = h.toObject();
  if (Array.isArray(h)) {
    h.forEach(function (x) {
      if (typeof x === 'string') { var i = x.indexOf(':'); if (i > 0) out.headers.push([x.slice(0, i).trim(), rep(x.slice(i + 1).trim())]); }
      else if (x && !x.disabled && x.key !== undefined) out.headers.push([String(x.key), rep(x.value === undefined ? '' : x.value)]);
    });
  } else if (typeof h === 'string') {
    h.split(/\r?\n/).forEach(function (l) { var i = l.indexOf(':'); if (i > 0) out.headers.push([l.slice(0, i).trim(), rep(l.slice(i + 1).trim())]); });
  } else if (h && typeof h === 'object') {
    Object.keys(h).forEach(function (k) { out.headers.push([k, rep(h[k])]); });
  }
  var b = spec.body;
  if (b !== undefined && b !== null) {
    if (typeof b === 'string') { out.mode = 'raw'; out.raw = rep(b); }
    else if (b.mode === 'urlencoded' || (b.urlencoded && !b.mode)) {
      out.mode = 'urlencoded';
      var u = b.urlencoded || [];
      if (Array.isArray(u)) u.forEach(function (x) { if (x && !x.disabled) out.urlencoded.push([String(x.key), rep(x.value === undefined ? '' : x.value)]); });
      else Object.keys(u).forEach(function (k) { out.urlencoded.push([k, rep(u[k])]); });
    } else if (b.mode === 'raw' || b.raw !== undefined) {
      out.mode = 'raw';
      out.raw = typeof b.raw === 'string' ? rep(b.raw) : JSON.stringify(b.raw);
      var lang = b.options && b.options.raw && b.options.raw.language;
      var hasCt = out.headers.some(function (x) { return x[0].toLowerCase() === 'content-type'; });
      if (!hasCt && (lang === 'json' || typeof b.raw === 'object')) out.headers.push(['Content-Type', 'application/json']);
    } else if (typeof b === 'object') {
      out.mode = 'raw'; out.raw = JSON.stringify(b);
      if (!out.headers.some(function (x) { return x[0].toLowerCase() === 'content-type'; })) out.headers.push(['Content-Type', 'application/json']);
    }
  }
  var r = JSON.parse(__sendNative(JSON.stringify(out)));
  var err = r.err !== undefined ? new Error(r.err) : null;
  var res = r.ok ? __makeResponse(r.ok) : null;
  if (typeof cb === 'function') { cb(err, res); return undefined; }
  return err ? Promise.reject(err) : Promise.resolve(res);
}

// ---------- pm ----------
var pm = {
  environment: __environment,
  collectionVariables: __collection,
  globals: __globals,
  variables: __variables,
  iterationData: __data,
  request: __request,
  response: __response,
  info: { requestName: __req.name, iteration: __in.iteration, eventName: __in.phase === 'pre' ? 'prerequest' : 'test' },
  expect: __expect,
  test: function (name, fn) {
    var t = { name: String(name), passed: true, error: null, skipped: false };
    try {
      if (typeof fn === 'function') fn();
    } catch (e) {
      t.passed = false;
      t.error = e && e.message !== undefined ? String(e.message) : String(e);
    }
    __out.tests.push(t);
  },
  sendRequest: __sendRequest,
  execution: { skipRequest: function () { __out.skip = true; } }
};
pm.test.skip = function (name) { __out.tests.push({ name: String(name), passed: true, error: null, skipped: true }); };
pm.environment.name = __in.environmentName;

// ---------- require ----------
// Libraries ship inside the app; each one is parsed the first time a script
// asks for it.
var __B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
function btoa(input) {
  var s = String(input), out = '';
  for (var i = 0; i < s.length; i += 3) {
    var a = s.charCodeAt(i), b = s.charCodeAt(i + 1), c = s.charCodeAt(i + 2);
    if (a > 255 || b > 255 || c > 255) throw new Error('btoa: the text has characters outside Latin-1');
    var n = (a << 16) | ((b || 0) << 8) | (c || 0);
    out += __B64.charAt((n >> 18) & 63) + __B64.charAt((n >> 12) & 63) +
      (i + 1 < s.length ? __B64.charAt((n >> 6) & 63) : '=') +
      (i + 2 < s.length ? __B64.charAt(n & 63) : '=');
  }
  return out;
}
function atob(input) {
  var s = String(input).replace(/[\s=]/g, ''), out = '', bits = 0, acc = 0;
  for (var i = 0; i < s.length; i++) {
    var v = __B64.indexOf(s.charAt(i));
    if (v < 0) throw new Error('atob: the text is not valid Base64');
    acc = (acc << 6) | v; bits += 6;
    if (bits >= 8) { bits -= 8; out += String.fromCharCode((acc >> bits) & 255); }
  }
  return out;
}
var crypto = {
  getRandomValues: function (arr) {
    for (var i = 0; i < arr.length; i++) arr[i] = __random32();
    return arr;
  },
  randomUUID: function () { return __uuid4(); }
};
function __uuid4() {
  var h = '';
  for (var i = 0; i < 4; i++) h += ('00000000' + (__random32() >>> 0).toString(16)).slice(-8);
  return h.slice(0, 8) + '-' + h.slice(8, 12) + '-4' + h.slice(13, 16) + '-' +
    ((parseInt(h.charAt(16), 16) & 3) | 8).toString(16) + h.slice(17, 20) + '-' + h.slice(20, 32);
}
var __modules = {
  atob: { exports: atob },
  btoa: { exports: btoa },
  uuid: { exports: { v4: __uuid4 } }
};
var __loading = {};
function require(name) {
  name = String(name);
  if (Object.prototype.hasOwnProperty.call(__modules, name)) return __modules[name].exports;
  var src = __loadModule(name);
  if (typeof src !== 'string') {
    throw new Error("Cannot find module '" + name + "'. Available: atob, btoa, crypto-js, lodash, moment, tv4, uuid");
  }
  var module = { exports: {} };
  __modules[name] = module;
  __loading[name] = true;
  try {
    new Function('module', 'exports', 'require', 'define', 'window', src)
      .call(module.exports, module, module.exports, require, undefined, undefined);
  } catch (e) {
    delete __modules[name];
    throw e;
  } finally {
    delete __loading[name];
  }
  return module.exports;
}
// Global names some scripts use without require.
[['CryptoJS', 'crypto-js'], ['_', 'lodash'], ['moment', 'moment'], ['tv4', 'tv4']].forEach(function (p) {
  Object.defineProperty(globalThis, p[0], {
    configurable: true,
    get: function () {
      // A library that looks for its own name while it loads sees nothing.
      if (__loading[p[1]]) return undefined;
      var v = require(p[1]);
      Object.defineProperty(globalThis, p[0], { value: v, writable: true, configurable: true });
      return v;
    },
    set: function (v) {
      Object.defineProperty(globalThis, p[0], { value: v, writable: true, configurable: true });
    }
  });
});

// ---------- legacy API (tests[...], responseBody, ...) ----------
var tests = {};
var environment = __environment.toObject();
var globals = __globals.toObject();
var request = { url: __req.url, method: __req.method, headers: __request.headers.toObject(), name: __req.name };
if (__response) {
  var responseBody = __response.text();
  var responseCode = { code: __response.code, name: __response.status };
  var responseTime = __response.responseTime;
  var responseHeaders = __response.headers.toObject();
}

function __finish() {
  Object.keys(tests).forEach(function (k) {
    __out.tests.push({ name: k, passed: !!tests[k], error: tests[k] ? null : 'was false', skipped: false });
  });
  return JSON.stringify(__out);
}
