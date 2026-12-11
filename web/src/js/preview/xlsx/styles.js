// styles.xml editor — minimal support for bold/italic/text-color/fill-color/border/alignment.
// Dedups by exact-string match, so repeated toggles of the same combination reuse the
// same font/fill/border/cellXf record instead of growing the tables unbounded.

function normalizeEmptyEl(xml, tag) {
  return xml.replace(new RegExp(`^<${tag}\\s*/>$`), `<${tag}></${tag}>`);
}

export function stylesLists(xml) {
  const fontsBlock = xml.match(/<fonts\b[^>]*>([\s\S]*?)<\/fonts>/);
  const fillsBlock = xml.match(/<fills\b[^>]*>([\s\S]*?)<\/fills>/);
  const bordersBlock = xml.match(/<borders\b[^>]*>([\s\S]*?)<\/borders>/);
  const xfsBlock = xml.match(/<cellXfs\b[^>]*>([\s\S]*?)<\/cellXfs>/);
  const fonts = fontsBlock
    ? [...fontsBlock[1].matchAll(/<font\/>|<font>[\s\S]*?<\/font>/g)].map((m) => normalizeEmptyEl(m[0], "font"))
    : [];
  const fills = fillsBlock
    ? [...fillsBlock[1].matchAll(/<fill\/>|<fill>[\s\S]*?<\/fill>/g)].map((m) => normalizeEmptyEl(m[0], "fill"))
    : [];
  const borders = bordersBlock
    ? [...bordersBlock[1].matchAll(/<border\b[^>]*\/>|<border\b[^>]*>[\s\S]*?<\/border>/g)].map((m) => m[0])
    : [];
  // Two fully separate top-level alternatives (not a shared-prefix group) — with
  // "<xf\b[^>]*(?:/>|>...)", a self-closing <xf/> immediately followed by an open-form
  // <xf>...</xf> gets merged into one match: [^>]* greedily reaches the tag's own ">",
  // the "/>" branch fails there, but ">[\s\S]*?</xf>" succeeds by swallowing through to
  // the *next* xf's closing tag before backtracking ever gets a chance to try "/>" instead.
  const xfs = xfsBlock ? [...xfsBlock[1].matchAll(/<xf\b[^>]*\/>|<xf\b[^>]*>[\s\S]*?<\/xf>/g)].map((m) => m[0]) : [];
  return { fonts, fills, borders, xfs };
}

// Replace a <tag>...</tag> list, or insert it fresh (in the first schema-valid slot found
// among afterTags) if the source styles.xml doesn't already have one — a minimal/unusual
// styles.xml missing e.g. <borders> would otherwise silently drop every border ever added.
function replaceOrInsertList(xml, tag, items, afterTags) {
  const re = new RegExp(`<${tag}\\b[^>]*>[\\s\\S]*?<\\/${tag}>`);
  const block = `<${tag} count="${items.length}">${items.join("")}</${tag}>`;
  if (re.test(xml)) return xml.replace(re, block);
  for (const t of afterTags) {
    const m = xml.match(new RegExp(`<${t}\\b`));
    if (m) return xml.slice(0, m.index) + block + xml.slice(m.index);
  }
  return xml.replace("</styleSheet>", block + "</styleSheet>");
}

export function rebuildStylesXml(xml, lists) {
  let out = xml;
  out = replaceOrInsertList(out, "fonts", lists.fonts, ["fills", "borders", "cellStyleXfs", "cellXfs"]);
  out = replaceOrInsertList(out, "fills", lists.fills, ["borders", "cellStyleXfs", "cellXfs"]);
  out = replaceOrInsertList(out, "borders", lists.borders, ["cellStyleXfs", "cellXfs"]);
  out = replaceOrInsertList(out, "cellXfs", lists.xfs, ["cellStyles", "dxfs", "tableStyles", "colors", "extLst"]);
  return out;
}

export function findOrPush(list, xml) {
  const i = list.indexOf(xml);
  if (i !== -1) return i;
  list.push(xml);
  return list.length - 1;
}

export function hasFontFlag(fontXml, tag) {
  return new RegExp(`<${tag}\\s*/>`).test(fontXml);
}

export function setFontFlag(fontXml, tag, on) {
  if (on === hasFontFlag(fontXml, tag)) return fontXml;
  if (on) return fontXml.replace("<font>", `<font><${tag}/>`);
  return fontXml.replace(new RegExp(`<${tag}\\s*/>`), "");
}

export function setFontColor(fontXml, hex) {
  const colorTag = `<color rgb="FF${hex.replace("#", "").toUpperCase()}"/>`;
  if (/<color\b[^>]*\/>/.test(fontXml)) return fontXml.replace(/<color\b[^>]*\/>/, colorTag);
  if (/<name\b/.test(fontXml)) return fontXml.replace(/<name\b/, colorTag + "<name ");
  return fontXml.replace("</font>", colorTag + "</font>");
}

export function makeSolidFill(hex) {
  return `<fill><patternFill patternType="solid"><fgColor rgb="FF${hex.replace("#", "").toUpperCase()}"/><bgColor indexed="64"/></patternFill></fill>`;
}

// All-sides thin border (on), or explicitly no border on any side (off).
export function makeAllBorder(on) {
  if (!on) return "<border><left/><right/><top/><bottom/><diagonal/></border>";
  const side = (tag) => `<${tag} style="thin"><color indexed="64"/></${tag}>`;
  return `<border>${side("left")}${side("right")}${side("top")}${side("bottom")}<diagonal/></border>`;
}

export function hasBorder(borderXml) {
  return /<left\s+style=/.test(borderXml || "");
}

// Insert-or-replace an attribute on the <xf ...> opening tag. Using ^<xf\b (rather than
// requiring a literal "<xf " with trailing space) also handles a bare self-closing <xf/>
// with no attributes at all, which CT_Xf's schema permits.
export function setXfAttr(xfXml, attr, value) {
  const re = new RegExp(`\\b${attr}="[^"]*"`);
  return re.test(xfXml) ? xfXml.replace(re, `${attr}="${value}"`) : xfXml.replace(/^<xf\b/, `<xf ${attr}="${value}"`);
}

export function cloneXfWithFontFill(xfXml, fontId, fillId) {
  let out = xfXml;
  out = setXfAttr(out, "fontId", fontId);
  out = setXfAttr(out, "fillId", fillId);
  out = setXfAttr(out, "applyFont", 1);
  out = setXfAttr(out, "applyFill", 1);
  return out;
}

// <alignment> is an inline child of <xf> (not a shared/deduped list like fonts/fills/
// borders), so this only needs to read/merge/write attributes on that one child element.
export function setXfAlignment(xfXml, props) {
  const existing = xfXml.match(/<alignment\b([^>]*)\/>/);
  const attrs = {};
  if (existing) {
    for (const m of existing[1].matchAll(/(\w+)="([^"]*)"/g)) attrs[m[1]] = m[2];
  }
  if (props.horizontal !== undefined) attrs.horizontal = props.horizontal;
  if (props.wrapText !== undefined) {
    if (props.wrapText) attrs.wrapText = "1";
    else delete attrs.wrapText;
  }
  const attrStr = Object.entries(attrs).map(([k, v]) => `${k}="${v}"`).join(" ");
  const newAlignment = attrStr ? `<alignment ${attrStr}/>` : "";

  let out = xfXml.trim();
  if (out.endsWith("/>")) out = out.slice(0, -2) + "></xf>"; // convert self-closing → open form
  out = existing
    ? out.replace(existing[0], newAlignment)
    : newAlignment
      ? out.replace(/^(<xf\b[^>]*>)/, `$1${newAlignment}`)
      : out;
  return newAlignment ? setXfAttr(out, "applyAlignment", 1) : out;
}

export function styleIndexOf(styleAttrs) {
  return +(styleAttrs.match(/\bs="(\d+)"/)?.[1] ?? 0);
}

export function withStyleIndex(styleAttrs, idx) {
  return /\bs="\d+"/.test(styleAttrs) ? styleAttrs.replace(/\bs="\d+"/, `s="${idx}"`) : ` s="${idx}"${styleAttrs}`;
}

// Apply a formatting op to one cell's style attrs, given the mutable
// {fonts,fills,borders,xfs} lists (mutated in place, deduped).
// kind: "bold" | "italic" | "color" | "fill" | "border" | "align-left" | "align-center" |
//       "align-right" | "wrap"
export function applyCellFormat(styleAttrs, lists, kind, turnOn, value) {
  const oldIdx = styleIndexOf(styleAttrs);
  const xf = lists.xfs[oldIdx] ?? '<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>';
  let newXf = xf;

  if (kind === "bold" || kind === "italic") {
    const fontId = +(xf.match(/\bfontId="(\d+)"/)?.[1] ?? 0);
    const tag = kind === "bold" ? "b" : "i";
    const newFontId = findOrPush(lists.fonts, setFontFlag(lists.fonts[fontId] ?? "<font></font>", tag, turnOn));
    newXf = cloneXfWithFontFill(xf, newFontId, +(xf.match(/\bfillId="(\d+)"/)?.[1] ?? 0));
  } else if (kind === "color") {
    const fontId = +(xf.match(/\bfontId="(\d+)"/)?.[1] ?? 0);
    const newFontId = findOrPush(lists.fonts, setFontColor(lists.fonts[fontId] ?? "<font></font>", value));
    newXf = cloneXfWithFontFill(xf, newFontId, +(xf.match(/\bfillId="(\d+)"/)?.[1] ?? 0));
  } else if (kind === "fill") {
    const newFillId = findOrPush(lists.fills, makeSolidFill(value));
    newXf = cloneXfWithFontFill(xf, +(xf.match(/\bfontId="(\d+)"/)?.[1] ?? 0), newFillId);
  } else if (kind === "border") {
    const newBorderId = findOrPush(lists.borders, makeAllBorder(turnOn));
    newXf = setXfAttr(setXfAttr(xf, "borderId", newBorderId), "applyBorder", 1);
  } else if (kind === "align-left" || kind === "align-center" || kind === "align-right") {
    newXf = setXfAlignment(xf, { horizontal: kind.slice("align-".length) });
  } else if (kind === "wrap") {
    newXf = setXfAlignment(xf, { wrapText: turnOn });
  }

  const newIdx = findOrPush(lists.xfs, newXf);
  return withStyleIndex(styleAttrs, newIdx);
}
