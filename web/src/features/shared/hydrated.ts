"use client";
import { useSyncExternalStore } from "react";

const subscribe = () => () => {};

/**
 * False while the browser shows the server-rendered HTML (before React has
 * attached its event handlers), true from the first client render on. Submit
 * buttons stay disabled until then: a disabled default button also blocks
 * implicit (Enter key) submission, so a form can never be submitted natively
 * and send what was typed (passwords included) to the page URL.
 */
export function useHydrated() {
  return useSyncExternalStore(
    subscribe,
    () => true,
    () => false,
  );
}
