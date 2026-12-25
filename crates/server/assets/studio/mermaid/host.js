// Page hôte de Mermaid pour le Studio de Neo : elle dessine le diagramme que la page parente lui envoie, dans
// ce cadre isolé (`sandbox="allow-scripts"`). Le SVG reste ICI : la page parente ne reçoit que « dessiné » ou le
// message d'erreur, jamais de balisage. Protocole (JSON texte, `postMessage`) :
//   page -> hôte : {action:"render", id, code, dark}
//   hôte -> page : {event:"ready"} | {event:"rendered", id} | {event:"error", id, message}
(function () {
  var out = document.getElementById("out");
  var n = 0;
  var dark = null;
  function post(m) {
    parent.postMessage(JSON.stringify(m), "*");
  }
  function init(d) {
    dark = !!d;
    document.documentElement.style.background = dark ? "#1b1d24" : "#ffffff";
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      theme: dark ? "dark" : "default",
      flowchart: { htmlLabels: false },
      logLevel: 5,
    });
  }
  async function render(code, id) {
    var key = "m" + ++n;
    try {
      await mermaid.parse(code);
      var r = await mermaid.render(key, code);
      out.innerHTML = r.svg;
      post({ event: "rendered", id: id });
    } catch (e) {
      // Mermaid laisse parfois un élément d'erreur dans la page : on le retire, l'ancien dessin reste affiché.
      var junk = document.getElementById("d" + key);
      if (junk) junk.remove();
      post({ event: "error", id: id, message: String((e && e.message) || e).slice(0, 600) });
    }
  }
  window.addEventListener("message", function (e) {
    if (e.source !== parent || typeof e.data !== "string") return;
    var m;
    try {
      m = JSON.parse(e.data);
    } catch (_) {
      return;
    }
    if (!m || m.action !== "render" || typeof m.code !== "string") return;
    if (dark === null || !!m.dark !== dark) init(m.dark);
    render(m.code.slice(0, 1048576), m.id);
  });
  init(false);
  post({ event: "ready" });
})();
