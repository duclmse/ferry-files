export function html(strings, ...vals) {
  return strings.reduce((out, str, i) => out + (vals[i - 1] ?? "") + str);
}
