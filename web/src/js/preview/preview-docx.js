const MAMMOTH_URL = "https://esm.sh/mammoth@1.12.0";

let _mammoth = null;
async function _getMammoth() {
  if (!_mammoth) _mammoth = await import(MAMMOTH_URL).then(m => m.default ?? m);
  return _mammoth;
}

export async function loadDocx(url, body) {
  const [res, mammoth] = await Promise.all([fetch(url), _getMammoth()]);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const { value } = await mammoth.convertToHtml({ arrayBuffer: await res.arrayBuffer() });
  if (!body.isConnected) return;
  body.innerHTML = `<div class="fcp-docx">${value || "<p><em>Empty document</em></p>"}</div>`;
}
