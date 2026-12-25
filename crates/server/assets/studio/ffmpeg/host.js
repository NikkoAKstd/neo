// Moteur vidéo du Studio de Neo : ffmpeg compilé en WebAssembly (@ffmpeg/core, un seul fil, sans
// SharedArrayBuffer), dans un cadre isolé `sandbox="allow-scripts"` sans interface. Les octets de la vidéo
// viennent de la WebUI par `postMessage` et y retournent ; rien ne sort de ce serveur (CSP : connect-src 'self').
// Protocole (objets, `ArrayBuffer` transférés) :
//   page -> hôte : {event:"ready"} | {event:"progress", id, ratio} | {event:"log", id, line}
//                 | {event:"done", id, data} | {event:"error", id, message}
//   hôte -> page : {action:"run", id, input, inputName, outputName, args} | {action:"cancel"}
(function () {
  function post(m, transfer) {
    parent.postMessage(m, "*", transfer || []);
  }

  // Le fil de travail : `exec` de ffmpeg bloque, il ne doit pas tenir la page.
  function workerMain() {
    var core = null;
    var tail = [];
    self.onmessage = function (e) {
      var m = e.data;
      Promise.resolve()
        .then(function () {
          if (m.type === "load") {
            importScripts(m.coreUrl);
            return self.createFFmpegCore({ wasmBinary: m.wasm }).then(function (c) {
              core = c;
              core.setLogger(function (d) {
                tail.push(String(d.message));
                if (tail.length > 12) tail.shift();
                self.postMessage({ type: "log", line: String(d.message) });
              });
              core.setProgress(function (d) {
                self.postMessage({ type: "progress", ratio: d.progress });
              });
              self.postMessage({ type: "loaded" });
            });
          }
          if (m.type === "run") {
            tail = [];
            core.FS.writeFile(m.inputName, new Uint8Array(m.input));
            core.setTimeout(-1);
            core.exec.apply(core, m.args);
            var ret = core.ret;
            core.reset();
            try { core.FS.unlink(m.inputName); } catch (_) {}
            if (ret !== 0) throw new Error("ffmpeg failed (" + ret + "): " + tail.slice(-4).join(" | "));
            var out = core.FS.readFile(m.outputName);
            try { core.FS.unlink(m.outputName); } catch (_) {}
            self.postMessage({ type: "done", data: out }, [out.buffer]);
          }
        })
        .catch(function (err) {
          self.postMessage({ type: "error", message: String((err && err.message) || err) });
        });
    };
  }

  var worker = null;
  var loading = null;
  var current = 0;
  var pending = null;

  function files() {
    return Promise.all([
      fetch("core.js").then(function (r) { if (!r.ok) throw new Error("core.js"); return r.blob(); }),
      fetch("core.wasm").then(function (r) { if (!r.ok) throw new Error("core.wasm"); return r.arrayBuffer(); }),
    ]);
  }

  function start() {
    if (loading) return loading;
    post({ event: "log", id: current, line: "download" });
    loading = files().then(function (f) {
      post({ event: "log", id: current, line: "starting" });
      var src = URL.createObjectURL(new Blob(["(" + workerMain.toString() + ")()"], { type: "text/javascript" }));
      worker = new Worker(src);
      var coreUrl = URL.createObjectURL(f[0]);
      return new Promise(function (resolve, reject) {
        worker.onmessage = function (e) {
          if (e.data.type === "loaded") {
            worker.onmessage = onWorker;
            // Un fil qui plante ensuite (mémoire, abandon de ffmpeg) : la page doit le savoir, pas attendre.
            worker.onerror = function (ev) { crash(ev && ev.message ? ev.message : "the video worker crashed"); };
            worker.onmessageerror = function () { crash("unreadable message from the video worker"); };
            post({ event: "log", id: current, line: "loaded" });
            resolve();
          } else if (e.data.type === "error") {
            reject(new Error(e.data.message));
          }
        };
        worker.onerror = function (e) { reject(new Error(e.message || "worker")); };
        worker.postMessage({ type: "load", coreUrl: coreUrl, wasm: f[1] }, [f[1]]);
      });
    });
    loading.catch(function () { loading = null; worker = null; });
    return loading;
  }

  function crash(message) {
    if (worker) worker.terminate();
    worker = null;
    loading = null;
    if (pending !== null) post({ event: "error", id: pending, message: message });
    pending = null;
  }

  function onWorker(e) {
    var d = e.data;
    if (d.type === "progress") post({ event: "progress", id: current, ratio: Math.max(0, Math.min(1, d.ratio || 0)) });
    else if (d.type === "log") post({ event: "log", id: current, line: d.line });
    else if (d.type === "done") { pending = null; post({ event: "done", id: current, data: d.data.buffer }, [d.data.buffer]); }
    else if (d.type === "error") { pending = null; post({ event: "error", id: current, message: d.message }); }
  }

  window.addEventListener("message", function (e) {
    var m = e.data;
    if (e.source !== parent || !m || typeof m !== "object") return;
    if (m.action === "run") {
      if (pending !== null) return post({ event: "error", id: m.id, message: "busy" });
      current = m.id;
      pending = m.id;
      start().then(function () {
        worker.postMessage({ type: "run", input: m.input, inputName: m.inputName, outputName: m.outputName, args: m.args }, [m.input]);
      }).catch(function (err) {
        pending = null;
        post({ event: "error", id: m.id, message: String((err && err.message) || err) });
      });
    } else if (m.action === "cancel") {
      // ffmpeg ne s'interrompt pas en plein calcul : on arrête le fil, le suivant recharge le moteur.
      if (worker) worker.terminate();
      worker = null;
      loading = null;
      if (pending !== null) post({ event: "error", id: pending, message: "cancelled" });
      pending = null;
    }
  });
  window.addEventListener("error", function (e) { crash(e && e.message ? e.message : "error"); });
  window.addEventListener("unhandledrejection", function (e) {
    crash(String((e && e.reason && e.reason.message) || (e && e.reason) || "rejected"));
  });
  post({ event: "ready" });
})();
