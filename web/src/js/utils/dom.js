// ─── $El — jQuery-like DOM wrapper ───────────────────────────────────────────

class $El {
  #els;

  constructor(els) {
    this.#els = els;
    // Numeric index access so callers can do id("foo")[0].property
    for (let i = 0; i < els.length; i++) this[i] = els[i];
  }

  get length() {
    return this.#els.length;
  }

  /** Raw element at index (default 0). */
  get(i = 0) {
    return this.#els[i];
  }

  [Symbol.iterator]() {
    return this.#els[Symbol.iterator]();
  }

  each(fn) {
    this.#els.forEach(fn);
    return this;
  }

  forEach(fn) {
    this.#els.forEach(fn);
    return this;
  }

  filter(fn) {
    return new $El(this.#els.filter(fn));
  }

  map(fn) {
    return this.#els.map(fn);
  }

  // ── Events ──────────────────────────────────────────────────────────────────

  on(evt, handler, opts) {
    this.#els.forEach((el) => el?.addEventListener(evt, handler, opts));
    return this;
  }

  off(evt, handler) {
    this.#els.forEach((el) => el?.removeEventListener(evt, handler));
    return this;
  }

  // ── Classes ─────────────────────────────────────────────────────────────────

  addClass(...cls) {
    this.#els.forEach((el) => el?.classList.add(...cls));
    return this;
  }

  removeClass(...cls) {
    this.#els.forEach((el) => el?.classList.remove(...cls));
    return this;
  }

  // Without force: toggles and returns the boolean result (mirrors classList.toggle).
  // With force: applies to all elements and returns this for chaining.
  toggleClass(cls, force) {
    if (force !== undefined) {
      this.#els.forEach((el) => el?.classList.toggle(cls, force));
      return this;
    }
    let result;
    this.#els.forEach((el) => {
      result = el?.classList.toggle(cls);
    });
    return result ?? false;
  }

  hasClass(cls) {
    return this.#els[0]?.classList.contains(cls) ?? false;
  }

  // ── Visibility ───────────────────────────────────────────────────────────────

  show() {
    this.#els.forEach((el) => {
      if (el) el.style.display = "";
    });
    return this;
  }

  hide() {
    this.#els.forEach((el) => {
      if (el) el.style.display = "none";
    });
    return this;
  }

  // ── Traversal ────────────────────────────────────────────────────────────────

  find(sel) {
    return new $El(this.#els.flatMap((el) => Array.from(el?.querySelectorAll(sel) ?? [])));
  }

  closest(sel) {
    return new $El(this.#els.map((el) => el?.closest(sel)).filter(Boolean));
  }

  first() {
    return new $El(this.#els.slice(0, 1));
  }
}

// ─── Factory ─────────────────────────────────────────────────────────────────
// Accepts: CSS selector string, Element, Document, Window, $El, or Array.
// Second argument narrows querySelector context (mirrors jQuery's $(sel, ctx)).

export function $(sel, ctx = document) {
  if (!sel) return new $El([]);
  if (sel instanceof $El) return sel;
  if (sel instanceof Element || sel === document || sel === window) return new $El([sel]);
  if (Array.isArray(sel)) return new $El(sel.filter(Boolean));
  if (typeof sel === "string") {
    const ctxEl = ctx instanceof $El ? ctx.get() : ctx;
    return new $El(Array.from((ctxEl ?? document).querySelectorAll(sel)));
  }
  return new $El([]);
}

// ─── Raw element accessors ────────────────────────────────────────────────────

export const id = (i) => document.getElementById(i);
export const q = (sel, ctx = document) => {
  // const ctxEl = ctx instanceof $El ? ctx.get() : ctx;
  // return new $El([ctxEl?.querySelector(sel)].filter(Boolean));
  return ctx?.querySelector(sel);
};
export const qa = (sel, ctx = document) => $(sel, ctx);
export const $$ = qa; // alias kept for direct dom.js importers

// ─── Compatibility shims ──────────────────────────────────────────────────────

export const idEvt = (i, evt, fn, opts) => $(`#${i}`).on(evt, fn, opts);
export const qEvt = (sel, evt, fn, ctx, opts) => $(sel, ctx).on(evt, fn, opts);
export const elementEvt = (el, evt, fn, opts) => $(el).on(evt, fn, opts);

export const addClass = (el, ...cls) => $(el).addClass(...cls);
export const removeClass = (el, ...cls) => $(el).removeClass(...cls);
export const toggleClass = (el, cls, force) => $(el).toggleClass(cls, force);
export const hasClass = (el, cls) => $(el).hasClass(cls);

export const idAddClass = (i, ...cls) => $(id(i)).addClass(...cls);
export const idRemoveClass = (i, ...cls) => $(id(i)).removeClass(...cls);
export const idToggleClass = (i, cls, force) => $(id(i)).toggleClass(cls, force);

export const show = (el) => $(el).show();
export const hide = (el) => $(el).hide();
