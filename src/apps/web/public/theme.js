// Before anything is drawn: dark, if this browser chose dark or follows a
// computer that is dark, and compact, if this browser chose compact.
// src/theme.ts and src/density.ts do the same once the client is running, and
// keep doing it; this is here so that a dark page does not flash light, nor a
// compact one comfortable, while those files are still on their way. A file
// rather than an inline script, so a content security policy that allows only
// this server's own scripts still allows it.
try {
  var kept = window.localStorage.getItem("xlarge.theme");
  var dark =
    kept === "dark" ||
    (kept !== "light" && window.matchMedia("(prefers-color-scheme: dark)").matches);
  var scheme = kept === "dark" ? "dark" : kept === "light" ? "light" : "light dark";
  var meta = document.querySelector('meta[name="color-scheme"]');
  if (meta) meta.setAttribute("content", scheme);
  if (dark) {
    document.documentElement.classList.add("dark");
  }
  if (window.localStorage.getItem("xlarge.density") === "compact") {
    document.documentElement.classList.add("compact");
  }
} catch (e) {
  // No storage: the client decides once it runs.
}
