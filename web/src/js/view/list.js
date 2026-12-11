import { escHtml, highlight, fmtSize, fmtDate, getIcon, isArchiveVisited } from "../utils/utils.js";
import { isSelected } from "../files/selection.js";
import { state } from "../state.js";
import { downloadUrl } from "../server/fetch.js";
import { html } from "../utils/html.js";
import { joinPath } from "../utils/path.js";

export function renderList(results, query) {
  if (!results.length) return "";

  const rows = results
    .map((item) => {
      const url = downloadUrl(item);
      const name = item.name || "";
      const path = item.path || "";
      const sel = isSelected(item);
      return html`<tr
        tabindex="-1"
        class="${[isArchiveVisited(url) ? "zip-visited" : "", sel ? "sel-active" : ""].filter(Boolean).join(" ")}"
        data-name="${escHtml(name)}"
        data-path="${escHtml(path)}"
        data-url="${escHtml(url)}"
        data-size="${escHtml(String(item.size ?? ""))}"
        data-type="${item.type}"
      >
        <td class="td-sel"><input type="checkbox" class="sel-cb" tabindex="-1"${sel ? " checked" : ""}></td>
        <td class="td-icon">${getIcon(name, item.type === "folder")}</td>
        <td class="td-name">
          <a
            class="down-link"
            href="${escHtml(url)}"
            target="_blank"
            title="${escHtml(joinPath(path, name))}"
          >
            ${highlight(name, query)}
          </a>
        </td>
        <td class="td-path path-breadcrumb" title="${escHtml(path)}">${escHtml(path)}</td>
        <td class="td-size">${fmtSize(item.size)}</td>
        <td class="td-date">${fmtDate(item.date_modified)}</td>
      </tr>`;
    })
    .join("");

  const { sort, asc } = state.search;
  const sortName = (name) => sort === name ? "sorted" : "";
  const sortArrow = (name) => sort === name ? (asc ? "↑" : "↓") : "";

  return html`<table class="list-table">
    <thead>
      <tr>
        <th class="td-sel"></th>
        <th class="td-icon"></th>
        <th data-col="name" class="${sortName("name")}">
          Name
          <span class="th-arrow">${sortArrow("name")}</span>
        </th>
        <th class="td-path">Path</th>
        <th
          class="td-size ${sortName("size")}"
          data-col="size"
        >
          Size
          <span class="th-arrow">${sortArrow("size")}</span>
        </th>
        <th
          class="td-date ${sortName("date_modified")}"
          data-col="date_modified"
        >
          Modified
          <span class="th-arrow">${sortArrow("date_modified")}</span>
        </th>
      </tr>
    </thead>
    <tbody>
      ${rows}
    </tbody>
  </table>`;
}
