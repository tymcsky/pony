// Stands in for the browser when a page wants to catch the mouse, as games do. A browser without a
// window cannot catch it on Windows, and must never catch the mouse of the person.
(() => {
  let caught = null;
  const change = (element) => {
    caught = element;
    setTimeout(() => document.dispatchEvent(new Event("pointerlockchange", { bubbles: true })));
  };
  const define = (type, name, what) =>
    Object.defineProperty(type.prototype, name, { configurable: true, ...what });

  define(Document, "pointerLockElement", {
    get() {
      return this === document && caught?.isConnected ? caught : null;
    },
  });
  define(Element, "requestPointerLock", {
    writable: true,
    value: function requestPointerLock() {
      // As in a browser, a page may do this only after a click or a key.
      if (!this.isConnected || !navigator.userActivation.isActive) {
        setTimeout(() => document.dispatchEvent(new Event("pointerlockerror", { bubbles: true })));
        const reason = "The page may catch the mouse only after a click or a key.";
        return Promise.reject(new DOMException(reason, "NotAllowedError"));
      }
      change(this);
      return Promise.resolve();
    },
  });
  define(Document, "exitPointerLock", {
    writable: true,
    value: function exitPointerLock() {
      if (caught) change(null);
    },
  });

  // The element that has the mouse gets all of its events.
  const passOn = (event) => {
    const element = document.pointerLockElement;
    if (!event.isTrusted || !element || event.target === element) return;
    event.stopImmediatePropagation();
    const isAllowed = element.dispatchEvent(new event.constructor(event.type, event));
    if (!isAllowed) event.preventDefault();
  };
  for (const kind of ["move", "down", "up"]) {
    addEventListener(`mouse${kind}`, passOn, { capture: true, passive: false });
    addEventListener(`pointer${kind}`, passOn, { capture: true, passive: false });
  }
  for (const kind of ["click", "dblclick", "auxclick", "contextmenu", "wheel"]) {
    addEventListener(kind, passOn, { capture: true, passive: false });
  }
  const letGo = (event) => {
    if (event.isTrusted && event.key === "Escape" && caught) change(null);
  };
  addEventListener("keydown", letGo, { capture: true });
  // Pony's own script asks with this event, because it does not share variables with the page.
  document.addEventListener("pony:caught", (event) => {
    if (document.pointerLockElement) event.preventDefault();
  });
})();
