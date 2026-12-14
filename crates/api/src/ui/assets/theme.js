// Runs in <head>, before the first paint: apply the theme this browser chose, so a dark page never
// flashes light. No choice stored = follow the system (the stylesheet's prefers-color-scheme).
(function () {
  try {
    var t = window.localStorage.getItem("lighttrack.theme");
    if (t === "light" || t === "dark") document.documentElement.setAttribute("data-theme", t);
  } catch (_) {}
})();
