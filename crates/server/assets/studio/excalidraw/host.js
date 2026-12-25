// Page hôte d'Excalidraw pour le Studio de Neo (cadre isolé `sandbox="allow-scripts"`). Protocole (JSON texte,
// `postMessage`) :
//   hôte -> page : {event:"ready"} | {event:"loaded"} | {event:"change", scene} | {event:"export", data}
//   page -> hôte : {action:"load", scene, dark, lang} | {action:"export"}
// `scene` est le JSON d'Excalidraw (`serializeAsJSON`). Une scène identique à celle chargée n'est jamais renvoyée :
// ouvrir un dessin ne crée pas de version.
(function () {
  var React = window.React, ReactDOM = window.ReactDOM, E = window.ExcalidrawLib;
  var api = null;
  var baseline = null;
  var lastJson = null;
  var timer = null;
  function post(m) {
    parent.postMessage(JSON.stringify(m), "*");
  }
  function signature(els) {
    return els.map(function (e) { return e.id + ":" + e.version + ":" + (e.isDeleted ? 1 : 0); }).join(",");
  }
  function emit(els, state, files) {
    var sig = signature(els);
    if (baseline === null) {
      baseline = sig;
      return;
    }
    if (sig === baseline) return;
    var json = E.serializeAsJSON(els, state, files, "local");
    if (json === lastJson) return;
    lastJson = json;
    post({ event: "change", scene: json });
  }
  function onChange(els, state, files) {
    clearTimeout(timer);
    timer = setTimeout(function () { emit(els, state, files); }, 600);
  }
  // Dit quand la scène est affichée (un aperçu peut alors être demandé). `onChange` n'en prévient pas : il n'est
  // pas appelé au seul chargement.
  function announce(a, expected, tries) {
    var loading = a.getAppState().isLoading || (expected && !a.getSceneElements().length);
    if (loading && tries < 50) {
      setTimeout(function () { announce(a, expected, tries + 1); }, 200);
      return;
    }
    post({ event: "loaded" });
  }
  function start(m) {
    var data = null;
    try {
      data = m.scene ? E.restore(JSON.parse(m.scene), null, null) : null;
    } catch (_) {
      data = null;
    }
    var initial = data ? { elements: data.elements, appState: data.appState, files: data.files, scrollToContent: true } : null;
    // Menu réduit : aucun lien vers des sites externes (ils ne s'ouvriraient pas dans ce cadre isolé).
    var D = E.MainMenu.DefaultItems;
    var menu = React.createElement(E.MainMenu, null,
      React.createElement(D.ClearCanvas), React.createElement(D.ChangeCanvasBackground), React.createElement(D.Help));
    var el = React.createElement(E.Excalidraw, {
      excalidrawAPI: function (a) {
        api = a;
        setTimeout(function () { announce(a, !!(data && data.elements.length), 0); }, 300);
        // Un dessin plus grand que l'écran (téléphone) s'ouvre en entier, pas centré à l'échelle 1.
        setTimeout(function () {
          var els = a.getSceneElements();
          if (els.length) a.scrollToContent(els, { fitToViewport: true, viewportZoomFactor: 0.9 });
        }, 100);
      },
      initialData: initial,
      theme: m.dark ? "dark" : "light",
      langCode: typeof m.lang === "string" ? m.lang : "en",
      onChange: onChange,
      UIOptions: { canvasActions: { loadScene: false, export: false, saveAsImage: false, saveToActiveFile: false } },
    }, menu);
    ReactDOM.createRoot(document.getElementById("root")).render(el);
  }
  function exportPng() {
    if (!api) return;
    E.exportToBlob({
      elements: api.getSceneElements(),
      appState: Object.assign({}, api.getAppState(), { exportBackground: true }),
      files: api.getFiles(),
      mimeType: "image/png",
      exportPadding: 10,
    }).then(function (blob) {
      var r = new FileReader();
      r.onload = function () { post({ event: "export", data: String(r.result) }); };
      r.readAsDataURL(blob);
    }).catch(function () { post({ event: "export", data: "" }); });
  }
  var started = false;
  window.addEventListener("message", function (e) {
    if (e.source !== parent || typeof e.data !== "string") return;
    var m;
    try {
      m = JSON.parse(e.data);
    } catch (_) {
      return;
    }
    if (!m) return;
    if (m.action === "load" && !started) {
      started = true;
      start(m);
    } else if (m.action === "export") {
      exportPng();
    }
  });
  post({ event: "ready" });
})();
