// The sign-in screen: the page is covered by it until fsd takes this browser's sign-in, with its
// token or (on fsd's own computer, with api.os_login) a user name and password. Signing in gives
// a cookie (fsd's `POST /session`) that stands for it on every request after, the browser's own
// too (pictures, downloads); nothing typed here is kept by the page.
import { elementEvt, id } from "../utils/utils.js";
import { state } from "../state.js";
import { base, detectServer, fsdHeaders } from "./server.js";
import { forgetPlaces } from "./fetch.js";
import { renderPlaces } from "../sidebar.js";
import { hideSecrets } from "../ui/ui-secrets.js";

const el = {
  screen: id("signin"),
  form: id("signin-form"),
  note: id("signin-note"),
  tokenField: id("signin-token-field"),
  token: id("signin-token"),
  loginFields: id("signin-login-fields"),
  user: id("signin-user"),
  password: id("signin-password"),
  ok: id("signin-ok"),
  retry: id("signin-retry"),
  error: id("signin-error"),
};

/** Who fsd takes this browser for: "token", "user", "anonymous", or null when it can't say. */
async function who() {
  try {
    const res = await fetch(`${base()}/session`, { headers: fsdHeaders() });
    if (res.status === 401) return "anonymous";
    if (!res.ok) return null;
    return (await res.json()).who ?? null;
  } catch {
    return null;
  }
}

function show({ note = "", error = "", form = true, retry = false } = {}) {
  const ways = state.fsdSignIn ?? {};
  el.screen.hidden = false;
  document.body.classList.add("signing-in");
  el.note.textContent = note;
  el.error.textContent = error;
  el.form.hidden = !form;
  el.retry.hidden = !retry;
  el.tokenField.hidden = !ways.token;
  el.loginFields.hidden = !ways.password;
  if (form) setTimeout(() => (ways.token ? el.token : el.user).focus(), 0);
}

function hide() {
  el.screen.hidden = true;
  document.body.classList.remove("signing-in");
  el.token.value = "";
  el.password.value = "";
  hideSecrets();
}

/**
 * Resolves once fsd takes this browser: at once when it's already signed in (its cookie, or the
 * token in Settings), or when fsd has no way to sign in and asks for none; else after the screen
 * is filled in.
 */
export function signIn() {
  if (!el.screen) return Promise.resolve();
  return new Promise((resolve) => {
    _done = () => {
      hide();
      // The sidebar starts before this screen: what it asked signed out was refused.
      forgetPlaces();
      renderPlaces();
      resolve();
    };
    check();
  });
}

let _done = null;

async function check() {
  show({ form: false, note: "Checking with fsd…" });
  await detectServer(true);
  if (!state.fsdUp) {
    show({ form: false, retry: true, note: `Can't reach fsd at ${base() || location.origin}. Start it, then try again.` });
    return;
  }
  const ways = state.fsdSignIn;
  if (!ways) return _done?.();
  if (!ways.token && !ways.password) {
    if (!ways.required) return _done?.();
    show({
      form: false,
      retry: true,
      note: 'fsd asks everyone to sign in but takes no sign-in: set api.auth_token_hash ("fsd generate-token" makes one) or api.os_login in its config.',
    });
    return;
  }
  const now = await who();
  if (now && now !== "anonymous") return _done?.();
  show({
    note: ways.token && ways.password
      ? "Sign in with fsd's token, or a user name and password of this computer."
      : ways.token
        ? "Sign in with fsd's token (\"fsd generate-token\" makes one)."
        : "Sign in with a user name and password of this computer.",
  });
}

const utf8Base64 = (s) => btoa(String.fromCharCode(...new TextEncoder().encode(s)));

async function submit() {
  const token = el.token.value.trim();
  const user = el.user.value.trim();
  const password = el.password.value;
  let authorization = null;
  if (token) authorization = `Bearer ${token}`;
  else if (user) authorization = `Basic ${utf8Base64(`${user}:${password}`)}`;
  if (!authorization) {
    el.error.textContent = el.tokenField.hidden ? "Type a user name and password." : "Type fsd's token.";
    return;
  }
  el.ok.disabled = true;
  el.error.textContent = "";
  try {
    const res = await fetch(`${base()}/session`, {
      method: "POST",
      headers: { Authorization: authorization, "X-Fsd-Session": "1" },
    });
    if (res.ok) return _done?.();
    let body = null;
    try {
      body = await res.json();
    } catch {}
    el.error.textContent =
      res.status === 401 || res.status === 403
        ? `fsd didn't take that: ${body?.error || "wrong token or password"}.`
        : `fsd couldn't sign you in: ${body?.error || res.statusText}.`;
    (token ? el.token : el.password).select();
  } catch (e) {
    el.error.textContent = `Can't reach fsd: ${e.message}`;
  } finally {
    el.ok.disabled = false;
  }
}

/** Signs this browser out and asks again. */
export async function signOut() {
  try {
    await fetch(`${base()}/session`, { method: "DELETE", headers: { "X-Fsd-Session": "1" } });
  } catch {}
  location.reload();
}

if (el.screen) {
  elementEvt(el.form, "submit", (e) => {
    e.preventDefault();
    submit();
  });
  elementEvt(el.retry, "click", () => check());
  // fsd stopped taking the sign-in (it restarted, or the session ran out): ask again, keeping
  // the page as it is underneath.
  elementEvt(globalThis, "fsd-signed-out", () => {
    if (!el.screen.hidden || !state.fsdSignIn) return;
    _done = hide;
    show({ note: "fsd asks you to sign in again.", });
  });
}
