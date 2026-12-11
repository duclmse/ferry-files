const SAMPLES = [
  ["4rem", "Aa Bb Cc"],
  ["2rem", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"],
  ["1.75rem", "abcdefghijklmnopqrstuvwxyz"],
  ["1.25rem", "0123456789  !@#$%^&*()_+{}|:<>?"],
  ["1.125rem", "The quick brown fox jumps over the lazy dog."],
  ["0.875rem", "Pack my box with five dozen liquor jugs."],
];

// Returns a cleanup fn that removes the injected @font-face rule.
export function loadFont(url, name, body) {
  const fontId = `pfont-${Date.now()}`;
  const styleEl = document.createElement("style");
  styleEl.textContent = `@font-face{font-family:"${fontId}";src:url("${url}");font-display:block}`;
  document.head.appendChild(styleEl);

  body.innerHTML = `<div class="fcp-font">${SAMPLES.map(
    ([size, text]) =>
      `<div class="fcp-font-row" style="font-family:'${fontId}';font-size:${size}">${text}</div>`
  ).join("")}</div>`;

  return () => styleEl.remove();
}
