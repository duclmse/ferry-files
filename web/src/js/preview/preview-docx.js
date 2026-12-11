// A Word document, read by ferry-logic (`office::read_doc`, in WebAssembly) as Ferry's preview
// reads it: paragraphs, lists, tables and pictures on a page of their own, every part escaped.
import { fetchBytes } from "./bytes.js";
import { docxHtml } from "../wasm/logic.js";

export async function loadDocx(url, body) {
  const bytes = await fetchBytes(url, "document");
  if (!body.isConnected) return;
  body.innerHTML = `<div class="fcp-docx">${docxHtml(bytes)}</div>`;
}
