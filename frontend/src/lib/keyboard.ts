/** Whether a key press is going to a cell's code editor. */
export function isInEditor(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest('.monaco-editor') !== null
}

/** Whether a key press is going into text: a field, or the code editor. */
export function isTyping(target: EventTarget | null): boolean {
  return isInEditor(target) || (target instanceof Element && target.closest('input, textarea, select, [contenteditable]') !== null)
}
