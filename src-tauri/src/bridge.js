// window.butler for the Tauri build. Mirrors src/main/preload.ts: the same
// channel names reach the Rust dispatcher (ipc_invoke / ipc_send), rejected
// calls throw an Error, and subscriptions return an unsubscribe function.
(() => {
  if (window.butler) return;
  // Debug aid: forward renderer failures to the backend log (ignored in release).
  const report = (message) => send('renderer-error', String(message).slice(0, 2000));
  window.addEventListener('error', (e) => report(e.message + ' @ ' + e.filename + ':' + e.lineno));
  window.addEventListener('unhandledrejection', (e) => report('unhandled: ' + (e.reason?.stack ?? e.reason)));
  // Tauri globals are resolved lazily; the renderer only calls these after load.
  const tauri = () => window.__TAURI__;
  async function invoke(channel, ...args) {
    try {
      return await tauri().core.invoke("ipc_invoke", { channel, args });
    } catch (error) {
      throw new Error(
        typeof error === "string" ? error : (error?.message ?? String(error)),
      );
    }
  }
  function send(channel, ...args) {
    tauri()
      .core.invoke("ipc_send", { channel, args })
      .catch(() => {});
  }
  function subscribe(channel, fn) {
    let stop;
    let cancelled = false;
    tauri()
      .webviewWindow.getCurrentWebviewWindow()
      .listen(channel, (event) => fn(event.payload))
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      });
    return () => {
      cancelled = true;
      if (stop) stop();
    };
  }
  const api = {
    snapshot: () => invoke("snapshot"),
    command: (text) => invoke("command", text),
    choose: (id) => invoke("choose", id),
    save: (settings, secrets) => invoke("save", settings, secrets),
    connect: () => invoke("connect"),
    disconnect: () => invoke("disconnect"),
    sync: () => invoke("sync"),
    testAI: () => invoke("test-ai"),
    discoverAI: (input) => invoke("discover-ai", input),
    configureAI: (input) => invoke("configure-ai", input),
    finishSetup: () => invoke("finish-setup"),
    help: (topic, provider) => invoke("help", topic, provider),
    removeAccount: (id) => invoke("remove-account", id),
    resetSetup: () => invoke("reset-setup"),
    restoreDefaultOAuth: () => invoke("restore-default-oauth"),
    createManual: (input) => invoke("create-manual", input),
    previewDelete: (calendarId, eventId, scope) =>
      invoke("preview-delete", calendarId, eventId, scope),
    confirmDelete: (ticket) => invoke("confirm-delete", ticket),
    cancelDelete: (ticket) => invoke("cancel-delete", ticket),
    getCalendarEvent: (c, e) => invoke("get-calendar-event", c, e),
    openCalendarEvent: (c, e) => invoke("open-calendar-event", c, e),
    previewEdit: (c, e, v) => invoke("preview-edit", c, e, v),
    confirmEdit: (t) => invoke("confirm-edit", t),
    cancelEdit: (t) => invoke("cancel-edit", t),
    snooze: (key, minutes) => invoke("snooze", key, minutes),
    done: (key) => invoke("done", key),
    settings: () => invoke("settings"),
    interactive: (value) => send("interactive", value),
    move: (x, y) => send("move", x, y),
    beginQuick: () => invoke("begin-quick"),
    endQuick: () => invoke("end-quick"),
    dragging: (value) => send("dragging", value),
    onPetLayout: (fn) => subscribe("pet-layout", fn),
    regions: (rects) => send("regions", rects),
    onPetVisible: (fn) => subscribe("pet-visible", fn),
    onClosePopup: (fn) => subscribe("close-popup", fn),
    onQuickAdd: (fn) => subscribe("quick-add", fn),
    onReply: (fn) => subscribe("reply", fn),
    onSnapshot: (fn) => subscribe("snapshot-changed", fn),
  };
  Object.defineProperty(window, "butler", {
    value: Object.freeze(api),
    writable: false,
    configurable: false,
  });
})();
