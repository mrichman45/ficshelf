// What form scripts expect to find in a PDF app, as far as it makes sense without one.
var $set = {}, $say = [], $hide = {}, $ro = {};
var $F = {};
IN.fields.forEach(function (f) { $F[f.name] = f; });
function $num(s) {
  if (typeof s === 'number') return s;
  s = String(s == null ? '' : s).trim();
  var neg = /^\(|^-|-$/.test(s), t = s.replace(/[^0-9.,eE]/g, '').replace(/[eE]/g, '');
  var c = t.lastIndexOf(','), d = t.lastIndexOf('.');
  if (c > d && (d >= 0 || (t.split(',').length === 2 && t.length - c !== 4))) t = t.replace(/\./g, '').replace(',', '.'); else t = t.replace(/,/g, '');
  if (!/[0-9]/.test(t)) return null;
  var n = parseFloat(t);
  return neg ? -n : n;
}
function $Field(name) { this.name = name; }
$Field.prototype = {
  get value() { var v = $F[this.name].value; return v !== '' && /^-?(\d+\.?\d*|\.\d+)$/.test(v) ? Number(v) : v; },
  set value(v) { v = v == null ? '' : String(v); if ($F[this.name].value !== v) { $F[this.name].value = v; $set[this.name] = v; } },
  get valueAsString() { return $F[this.name].value; },
  get type() { return $F[this.name].type; },
  get display() { return $hide[this.name] ? 1 : 0; },
  set display(v) { $hide[this.name] = v === 1 || v === 3; },
  get hidden() { return !!$hide[this.name]; },
  set hidden(v) { $hide[this.name] = !!v; },
  get readonly() { return !!$ro[this.name]; },
  set readonly(v) { $ro[this.name] = !!v; },
  getArray: function () { return [this]; },
  isBoxChecked: function () { var v = $F[this.name].value; return v !== '' && v !== 'Off'; },
  checkThisBox: function (n, on) { this.value = on === false ? 'Off' : 'Yes'; },
  getItemAt: function (n) { return ''; },
  setFocus: function () {}, setAction: function () {}, buttonSetCaption: function () {}, setItems: function () {}
};
function $Group(name, all) { this.name = name; this.$all = all; }
$Group.prototype = {
  getArray: function () { return this.$all.map(function (n) { return new $Field(n); }); },
  get value() { return ''; }, set value(v) { this.getArray().forEach(function (f) { f.value = v; }); },
  set display(v) { this.getArray().forEach(function (f) { f.display = v; }); },
  set hidden(v) { this.getArray().forEach(function (f) { f.hidden = v; }); },
  set readonly(v) { this.getArray().forEach(function (f) { f.readonly = v; }); }
};
function getField(n) {
  n = String(n);
  if ($F[n]) return new $Field(n);
  var all = Object.keys($F).filter(function (k) { return k.indexOf(n + '.') === 0; });
  return all.length ? new $Group(n, all) : null;
}
var numFields = IN.fields.length;
function getNthFieldName(n) { return IN.fields[n] && IN.fields[n].name; }
function resetForm(v) { (v ? [].concat(v) : Object.keys($F)).forEach(function (n) { var g = getField(n); if (g) g.getArray().forEach(function (f) { f.value = /box|radio/.test(f.type) ? 'Off' : ($F[f.name].start || ''); }); }); }
function calculateNow() {}
function print() {} function submitForm() {} function mailDoc() {} function mailForm() {} function saveAs() {} function addScript() {}
var display = { visible: 0, hidden: 1, noPrint: 2, noView: 3 }, color = { transparent: ['T'], black: ['G', 0], white: ['G', 1], red: ['RGB', 1, 0, 0], green: ['RGB', 0, 1, 0], blue: ['RGB', 0, 0, 1] }, border = {}, font = {}, style = {};
var app = { viewerVersion: 11, viewerType: 'Reader', viewerVariation: 'Reader', platform: 'WIN', language: 'ENU', calculate: true, runtimeHighlight: true, formsVersion: 11,
  alert: function (m) { if (m && typeof m === 'object') m = m.cMsg; if ($say.length < 5) $say.push(String(m).slice(0, 300)); return 1; },
  beep: function () {}, response: function () { return null; }, setTimeOut: function () {}, setInterval: function () {}, clearTimeOut: function () {}, execMenuItem: function () {}, launchURL: function () {}, popUpMenu: function () {} };
var console = { println: function () {}, show: function () {}, clear: function () {} };
var $M = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'], $D = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
function $two(n) { return (n < 10 ? '0' : '') + n; }
var util = {
  printd: function (f, d) {
    if (f === 0) f = 'D:yyyymmddHHMMss'; if (f === 1) f = 'yyyy.mm.dd HH:MM:ss'; if (f === 2) f = 'm/d/yy h:MM:ss tt';
    var h = d.getHours(), t = { yyyy: d.getFullYear(), yy: $two(d.getFullYear() % 100), mmmm: $M[d.getMonth()], mmm: $M[d.getMonth()].slice(0, 3), mm: $two(d.getMonth() + 1), m: d.getMonth() + 1, dddd: $D[d.getDay()], ddd: $D[d.getDay()].slice(0, 3), dd: $two(d.getDate()), d: d.getDate(), HH: $two(h), H: h, hh: $two(h % 12 || 12), h: h % 12 || 12, MM: $two(d.getMinutes()), M: d.getMinutes(), ss: $two(d.getSeconds()), s: d.getSeconds(), tt: h < 12 ? 'am' : 'pm', t: h < 12 ? 'a' : 'p' };
    return f.replace(/\\(.)|yyyy|yy|mmmm|mmm|mm|m|dddd|ddd|dd|d|HH|H|hh|h|MM|M|ss|s|tt|t/g, function (k, q) { return q || t[k]; });
  },
  scand: function (f, s) {
    s = String(s).trim(); if (!s) return null;
    var n = s.match(/\d+/g) || [], o = (f.match(/y+|m+|d+|HH?|hh?|MM?|ss?/g) || []), now = new Date(), y = now.getFullYear(), m = 0, d = 1, h = 0, mi = 0, se = 0, k = 0, word = s.match(/[A-Za-z]{3,}/g) || [], mon = -1;
    word.forEach(function (w) { $M.forEach(function (x, i) { if (x.slice(0, 3).toLowerCase() === w.slice(0, 3).toLowerCase()) mon = i; }); });
    if (mon >= 0) m = mon;
    if (n[0] && n[0].length === 4 && /y/.test(f) && n.length > 2) o = ['yyyy', 'mm', 'dd', 'HH', 'MM', 'ss'];
    for (var i = 0; i < o.length; i++) {
      var c = o[i];
      if (c === 'ddd' || c === 'dddd' || (c[0] === 'm' && mon >= 0)) continue;
      if (k >= n.length) break;
      var v = Number(n[k++]);
      if (c[0] === 'y') y = v < 50 && n[k - 1].length < 3 ? 2000 + v : v < 100 && n[k - 1].length < 3 ? 1900 + v : v; else if (c[0] === 'm') m = v - 1; else if (c[0] === 'd') d = v; else if (c[0] === 'H' || c[0] === 'h') h = v; else if (c[0] === 'M') mi = v; else se = v;
    }
    if (k === 0 && mon < 0) return null;
    if (/p\.?m/i.test(s) && h < 12) h += 12; if (/a\.?m/i.test(s) && h === 12) h = 0;
    var r = new Date(y, m, d, h, mi, se);
    return isNaN(r) || r.getMonth() !== m || r.getDate() !== d ? null : r;
  },
  printf: function (f) {
    var a = arguments, k = 1;
    return String(f).replace(/%(,([0-4]))?([+ 0#]*)(\d*)(?:\.(\d+))?([dfsxX%])/g, function (_, c, sep, flags, w, p, t) {
      if (t === '%') return '%';
      var v = a[k++], s;
      if (t === 's') s = String(v); else if (t === 'x' || t === 'X') { s = Math.floor(v).toString(16); if (t === 'X') s = s.toUpperCase(); } else { s = $sep(t === 'd' ? String(Math.abs(Math.trunc(v))) : Math.abs(Number(v)).toFixed(p === undefined ? 6 : Number(p)), sep === undefined ? 1 : Number(sep)); if (v < 0) s = '-' + s; else if (flags.indexOf('+') >= 0) s = '+' + s; }
      while (s.length < Math.min(Number(w || 0), 200)) s = (flags.indexOf('0') >= 0 ? '0' : ' ') + s;
      return s;
    });
  },
  printx: function (f, s) {
    s = String(s); var k = 0, o = '';
    for (var i = 0; i < f.length; i++) {
      var c = f[i], re = c === '9' ? /\d/ : c === 'A' ? /[A-Za-z]/ : c === 'X' ? /[A-Za-z0-9]/ : c === '?' ? /./ : null;
      if (!re) { o += c; continue; }
      while (k < s.length && !re.test(s[k])) k++;
      if (k >= s.length) break;
      o += s[k++];
    }
    return o;
  }
};
// 0: 1,234.56  1: 1234.56  2: 1.234,56  3: 1234,56  4: 1'234.56
function $sep(s, n) {
  var p = s.split('.'), g = n === 0 ? ',' : n === 2 ? '.' : n === 4 ? "'" : '';
  if (g) p[0] = p[0].replace(/\B(?=(\d{3})+$)/g, g);
  return p.join(n === 2 || n === 3 ? ',' : '.');
}
function AFMakeNumber(s) { return $num(s); }
function AFExtractNums(s) { return String(s).match(/\d+/g); }
function $round(n, d) { var p = Math.pow(10, d); return Math.round((Math.abs(n) + 1e-10) * p) / p * (n < 0 ? -1 : 1); }
function AFNumber_Format(dec, sep, neg, cs, cur, pre) {
  var n = $num(event.value);
  if (n === null) { event.value = ''; return; }
  n = $round(n, dec);
  var s = $sep(Math.abs(n).toFixed(dec), sep);
  s = pre ? (cur || '') + s : s + (cur || '');
  event.value = n < 0 ? (neg >= 2 ? '(' + s + ')' : neg === 1 ? s : '-' + s) : s;
}
function AFPercent_Format(dec, sep, pre) { var n = $num(event.value); if (n === null) { event.value = ''; return; } n = $round(n * 100, dec); var s = (n < 0 ? '-' : '') + $sep(Math.abs(n).toFixed(dec), sep || 0); event.value = pre ? '%' + s : s + '%'; }
function AFDate_FormatEx(f) { if (!event.value) return; var d = util.scand(f, event.value); if (d) event.value = util.printd(f, d); }
function AFDate_Format(n) { AFDate_FormatEx(['m/d', 'm/d/yy', 'mm/dd/yy', 'mm/yy', 'd-mmm', 'd-mmm-yy', 'dd-mmm-yy', 'yy-mm-dd', 'mmm-yy', 'mmmm-yy', 'mmm d, yyyy', 'mmmm d, yyyy', 'm/d/yy h:MM tt', 'm/d/yy HH:MM'][n] || 'm/d/yy'); }
function AFTime_FormatEx(f) { if (!event.value) return; var d = util.scand('H:M:s', event.value); if (d) event.value = util.printd(f, d); }
function AFTime_Format(n) { AFTime_FormatEx(['HH:MM', 'h:MM tt', 'HH:MM:ss', 'h:MM:ss tt'][n] || 'HH:MM'); }
function AFSpecial_Format(n) { var s = String(event.value); if (!s) return; var d = s.replace(/\D/g, ''); event.value = n === 0 ? util.printx('99999', d) : n === 1 ? util.printx('99999-9999', d) : n === 2 ? (d.length > 7 ? util.printx('(999) 999-9999', d) : util.printx('999-9999', d)) : util.printx('999-99-9999', d); }
function AFRange_Validate(g, lo, l, hi) { var n = $num(event.value); if (n === null) return; if ((g && n < lo) || (l && n > hi)) { app.alert(g && l ? 'Enter a number from ' + lo + ' to ' + hi + '.' : g ? 'Enter ' + lo + ' or more.' : 'Enter ' + hi + ' or less.'); event.rc = false; } }
function AFSimple_Calculate(how, names) {
  var v = [];
  (typeof names === 'string' ? names.split(',') : Array.prototype.slice.call(names)).forEach(function (n) { String(n).split(',').forEach(function (n) { var f = getField(n.trim()); if (f) f.getArray().forEach(function (f) { if (f.name !== event.targetName) v.push($num(f.valueAsString) || 0); }); }); });
  var s = v.reduce(function (a, b) { return a + b; }, 0);
  var r = how === 'SUM' ? s : how === 'AVG' ? (v.length ? s / v.length : 0) : how === 'PRD' ? (v.length ? v.reduce(function (a, b) { return a * b; }, 1) : 0) : how === 'MIN' ? (v.length ? Math.min.apply(null, v) : 0) : v.length ? Math.max.apply(null, v) : 0;
  event.value = Math.round(r * 1e6) / 1e6;
}
function AFSimple(how, a, b) { a = $num(a) || 0; b = $num(b) || 0; return how === 'AVG' ? (a + b) / 2 : how === 'SUM' ? a + b : how === 'PRD' ? a * b : how === 'MIN' ? Math.min(a, b) : Math.max(a, b); }
function AFMergeChange(e) { return e.value; }
function AFNumber_Keystroke() {} function AFPercent_Keystroke() {} function AFDate_Keystroke() {} function AFDate_KeystrokeEx() {} function AFTime_Keystroke() {} function AFSpecial_Keystroke() {} function AFSpecial_KeystrokeEx() {}
var event = {};
function $event(name, type, value) { event = { name: type, type: 'Field', target: $F[name] ? new $Field(name) : null, targetName: name, source: null, value: value, rc: true, willCommit: true, change: '', changeEx: '', selStart: 0, selEnd: 0 }; return event; }
var $doc = globalThis;
