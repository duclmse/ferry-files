import { elementEvt } from "./dom";

/**
 * @param {Element} el
 * @param {{ onLeft?, onRight?, onUp?, onDown? }} handlers
 * @param {{ threshold?: number, restraint?: number, edgeStart?: number }} opts
 *   edgeStart: if set, only fire if the touch started within that many px from the
 *     relevant edge (e.g. edgeStart=60 for a left-edge swipe-to-open gesture)
 */
export function initSwipe(
  el,
  { onLeft, onRight, onUp, onDown } = {},
  { threshold = 50, restraint = 100, edgeStart = 0 } = {}
) {
  let startX = 0;
  let startY = 0;

  elementEvt(
    el,
    "touchstart",
    (e) => {
      const t = e.changedTouches[0];
      startX = t.pageX;
      startY = t.pageY;
    },
    { passive: true }
  );

  elementEvt(
    el,
    "touchend",
    (e) => {
      const t = e.changedTouches[0];
      const dx = t.pageX - startX;
      const dy = t.pageY - startY;

      if (Math.abs(dx) >= threshold && Math.abs(dy) <= restraint) {
        if (dx > 0) {
          if (!edgeStart || startX <= edgeStart) onRight?.();
        } else {
          onLeft?.();
        }
      } else if (Math.abs(dy) >= threshold && Math.abs(dx) <= restraint) {
        dy > 0 ? onDown?.() : onUp?.();
      }
    },
    { passive: true }
  );
}
