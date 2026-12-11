// A Word document, read by ferry-logic (`office::read_doc`, in WebAssembly) as Ferry's preview
// reads it: paragraphs, lists, tables and pictures on a page of their own, every part escaped.
// Only the parts of the file it uses are fetched.
import { docxHtml } from "../wasm/logic.js";

export async function loadDocx(url, body) {
  const html = await docxHtml(url);
  if (!body.isConnected) return;
  body.innerHTML = `<div class="fcp-docx">${html}</div>`;
}
