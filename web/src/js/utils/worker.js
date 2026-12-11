// Creates a Worker from an inline source string (no separate file needed).
export function makeInlineWorker(src) {
  return new Worker(URL.createObjectURL(new Blob([src], { type: "application/javascript" })));
}
