/**
 * A full page load of another URL, used after a change that moves the page
 * (a new path, a transfer, a deletion). A module of its own so tests can mock it.
 */
export function navigate(url: string, { replace = false } = {}) {
  if (replace) location.replace(url);
  else location.assign(url);
}
