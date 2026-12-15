import { PAGE_SIZE, q } from "../utils/utils.js";
import { html } from "../utils/html.js";

export function renderPagination(pane, total, offset) {
  const slot = q(".pagination-slot", pane.rootEl);
  if (!slot) return;

  const totalPages = Math.ceil(total / PAGE_SIZE);
  const currentPage = Math.floor(offset / PAGE_SIZE);
  if (totalPages <= 1) {
    slot.innerHTML = "";
    return;
  }

  let pages = "";
  const win = 2;
  for (let i = 0; i < totalPages; i++) {
    if (i === 0 || i === totalPages - 1 || (i >= currentPage - win && i <= currentPage + win)) {
      pages += html`<button class="page-btn${i === currentPage ? " active" : ""}" data-page="${i}">
        ${i + 1}
      </button>`;
    } else if (i === currentPage - win - 1 || i === currentPage + win + 1) {
      pages += html`<span class="pagination-ellipsis">…</span>`;
    }
  }

  slot.innerHTML = html`<div class="pagination">
    <button class="page-btn" data-page="${currentPage - 1}" ${currentPage === 0 ? "disabled" : ""}>
      ←
    </button>
    <span class="pagination-pages">${pages}</span>
    <span class="pagination-label">${currentPage + 1} / ${totalPages}</span>
    <button
      class="page-btn"
      data-page="${currentPage + 1}"
      ${currentPage >= totalPages - 1 ? "disabled" : ""}
    >
      →
    </button>
  </div>`;
}
