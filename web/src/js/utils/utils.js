export {
  id, q, qa, idEvt, qEvt, elementEvt, addClass, removeClass, toggleClass,
  hasClass, idAddClass, idRemoveClass, idToggleClass, show, hide,
} from "./dom.js";
export { persist, load, markArchiveVisited, isArchiveVisited } from "./storage.js";
export { getFileExt, fmtSize, fmtDate, highlight } from "./format.js";
export { escHtml, escAttr } from "./xml.js";
export { ICON_MAP, EXT_TYPES, PREVIEW_EXTS, getFileType, getPreviewType, getIcon, is, typeOf } from "./filetype.js";
export { showToast, openCtx } from "./overlay.js";
export { initSwipe } from "./swipe.js";

export const PAGE_SIZE = 100;
export const FILTER_LABELS = {
  all: "All",
  folder: "Folders",
  image: "Images",
  video: "Videos",
  doc: "Docs",
};

export const debug = __DEBUG__ ? console.log.bind(console) : () => {};
