// Pure search-box parsing — no DOM access, no side effects.

// Supported directives: path  sort  type  view  re  cs  ww
// Values with spaces: key="my value"  key='my value'
// Bare words without a recognized key become the query.
export function parseSearchBox(raw) {
  const dirs = { path: null, sort: null, type: null, view: null, re: null, cs: null, ww: null };
  const terms = [];
  const re = /(\w+)[=:](?:"([^"]*)"|'([^']*)'|(\S*))|(\S+)/g;
  let m;
  while ((m = re.exec(raw)) !== null) {
    const key = m[1]?.toLowerCase();
    const val = m[2] ?? m[3] ?? m[4] ?? "";
    const bare = m[5];
    if (key !== undefined && key in dirs) {
      dirs[key] = val;
    } else {
      terms.push(m[0]);
    }
  }
  return { ...dirs, query: terms.join(" ") };
}

export function parseBool(val) {
  if (val === null) return null;
  return val === "1" || val === "true" || val === "on" || val === "yes";
}
