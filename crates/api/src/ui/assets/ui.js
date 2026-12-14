// LightTrack viewer — the only script of our own. Everything works without it except attaching a
// key in enforced mode; with it: the key travels as `Authorization: Bearer` on every htmx request,
// rows and the switcher answer the keyboard, commands copy, and the drill-in takes focus.
(function () {
  "use strict";
  var KEY = "lighttrack.read-key";
  var store = window.sessionStorage;
  document.documentElement.classList.add("js");

  function getKey() { try { return store.getItem(KEY) || ""; } catch (_) { return ""; } }
  function setKey(v) { try { v ? store.setItem(KEY, v) : store.removeItem(KEY); } catch (_) {} }
  function $(sel, root) { return (root || document).querySelector(sel); }

  // The key never rides in a URL or a cookie: only on the requests htmx makes from this tab.
  document.addEventListener("htmx:configRequest", function (e) {
    var k = getKey();
    if (k) e.detail.headers["Authorization"] = "Bearer " + k;
  });

  function reloadApp() {
    if (!window.htmx) { location.reload(); return; }
    window.htmx.ajax("GET", location.pathname + location.search, { target: "#app", swap: "outerHTML" });
  }

  // Locked first paint (enforced mode): if this tab already holds a key, load the data with it.
  function boot() {
    if (document.body.dataset.auth === "need" && getKey()) reloadApp();
    unhideCopy(document);
  }

  // A row click swaps only #drill; once it settles, the cases take focus and come into view.
  var drillPending = false;
  document.addEventListener("htmx:beforeRequest", function (e) {
    drillPending = !!(e.detail.target && e.detail.target.id === "drill");
  });
  document.addEventListener("htmx:afterSettle", function () {
    if (document.body.dataset.auth === "need" && $("#main .hero")) document.body.dataset.auth = "ok";
    unhideCopy(document);
    if (!drillPending) return;
    drillPending = false;
    var drill = $("#drill.card");
    if (!drill) return;
    drill.focus({ preventScroll: true });
    var reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    drill.scrollIntoView({ behavior: reduce ? "auto" : "smooth", block: "nearest" });
  });

  // The matrix row that is open in the drill-in follows the URL, including when the drill closes.
  document.addEventListener("htmx:pushedIntoHistory", function () {
    var run = new URLSearchParams(location.search).get("run");
    document.querySelectorAll("#matrix tbody tr[data-run]").forEach(function (tr) {
      var on = tr.getAttribute("data-run") === run;
      tr.classList.toggle("is-selected", on);
      if (on) tr.setAttribute("aria-current", "true"); else tr.removeAttribute("aria-current");
    });
  });

  // A refused key on an in-page request: keep what is on screen and ask again.
  document.addEventListener("htmx:responseError", function (e) {
    if (e.detail.xhr && e.detail.xhr.status === 401) openKey("That key was refused. Paste a valid read key.");
  });

  // Key dialog
  function openKey(msg) {
    var d = $("#keydlg");
    if (!d || d.open) return;
    var input = $("#keyinput");
    input.value = "";
    input.setCustomValidity("");
    $("#keymsg").textContent = msg || "";
    if (typeof d.showModal === "function") d.showModal(); else d.setAttribute("open", "");
    input.focus();
  }
  document.addEventListener("submit", function (e) {
    if (e.target.id !== "keyform") return;
    e.preventDefault();
    var v = $("#keyinput").value.trim();
    if (!v) return;
    setKey(v);
    $("#keydlg").close();
    reloadApp();
  });

  document.addEventListener("click", function (e) {
    var t = e.target.closest ? e.target : e.target.parentElement;
    if (!t) return;
    if (t.closest("[data-theme-toggle]")) { cycleTheme(); return; }
    if (t.closest("[data-open-key]")) { openKey(); return; }
    if (t.closest("[data-close-key]")) { $("#keydlg").close(); return; }
    if (t.closest("[data-forget-key]")) { setKey(""); $("#keydlg").close(); location.reload(); return; }
    var copy = t.closest("[data-copy]");
    if (copy) { copyText(copy); return; }
    // Clicking anywhere outside an open switcher closes it; choosing an item does too.
    document.querySelectorAll("details[data-switcher][open]").forEach(function (sw) {
      if (!sw.contains(t) || t.closest(".sw-item")) sw.removeAttribute("open");
    });
  });

  function copyText(btn) {
    var text = btn.getAttribute("data-copy");
    var done = function () {
      var tip = btn.querySelector(".copied");
      if (!tip) return;
      tip.textContent = "Copied";
      setTimeout(function () { tip.textContent = ""; }, 1400);
    };
    if (navigator.clipboard) navigator.clipboard.writeText(text).then(done, function () {});
  }
  function unhideCopy(root) {
    root.querySelectorAll("[data-theme-toggle][hidden]").forEach(function (b) { b.hidden = false; });
    if (!navigator.clipboard) return;
    root.querySelectorAll("[data-copy][hidden]").forEach(function (b) { b.hidden = false; });
  }

  // Theme: system -> light -> dark -> system. The button's word is picked by CSS from <html
  // data-theme>, so a swapped top bar is right without asking this script again.
  var THEME = "lighttrack.theme";
  function cycleTheme() {
    var root = document.documentElement;
    var cur = root.getAttribute("data-theme");
    var next = cur === "light" ? "dark" : cur === "dark" ? "" : "light";
    if (next) root.setAttribute("data-theme", next); else root.removeAttribute("data-theme");
    try { next ? localStorage.setItem(THEME, next) : localStorage.removeItem(THEME); } catch (_) {}
  }

  // Keyboard: arrows walk the matrix rows, Escape closes what is open (switcher, then cases).
  document.addEventListener("keydown", function (e) {
    var a = document.activeElement;
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && a && a.hasAttribute("data-row-link")) {
      var links = Array.prototype.slice.call(document.querySelectorAll("[data-row-link]"));
      var i = links.indexOf(a) + (e.key === "ArrowDown" ? 1 : -1);
      if (links[i]) { links[i].focus(); e.preventDefault(); }
      return;
    }
    if (e.key !== "Escape" || $("#keydlg[open]")) return;
    var sw = $("details[data-switcher][open]");
    if (sw) { sw.removeAttribute("open"); $("summary", sw).focus(); return; }
    var tag = a && a.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA") return;
    var close = $("[data-close-drill]");
    if (close) { e.preventDefault(); close.click(); }
  });

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", boot);
  else boot();
})();
