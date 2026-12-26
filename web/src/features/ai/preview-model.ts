import { z } from "zod";
import type { Models } from "@/lib/api/client";

export type PageNote = Models["AiPageNote"];

/** Notes one message can carry. */
export const MAX_NOTES = 10;
/** The server's limit for one note's text, in UTF-8 bytes. */
export const MAX_NOTE = 2000;

export type PreviewMode = "browse" | "element" | "area";

export type Device = "fit" | "desktop" | "tablet" | "phone";
/** Widths the site can be shown at; `fit` is the pane's own. */
export const DEVICES: Record<
  Device,
  { label: string; hint: string; width?: number }
> = {
  fit: { label: "Fit", hint: "As wide as this pane" },
  desktop: { label: "Desktop", hint: "1280 px", width: 1280 },
  tablet: { label: "Tablet", hint: "768 px", width: 768 },
  phone: { label: "Phone", hint: "390 px", width: 390 },
};
export const isDevice = (value: unknown): value is Device =>
  typeof value === "string" && value in DEVICES;

const path = z.string().startsWith("/").max(2048);
const size = z.number().int().min(0).max(100_000);
const place = z.number().int().min(-1_000_000).max(10_000_000);
const extent = z.number().int().min(0).max(10_000_000);

/**
 * What the picker inside the preview says (crates/bigit-server/src/preview/
 * picker.js). The page can send anything it likes, so nothing passes that is
 * not one of these, and all of it is only ever shown as text.
 */
const message = z.discriminatedUnion("type", [
  z.object({ type: z.literal("ready"), path, title: z.string().max(300) }),
  z.object({ type: z.literal("page"), path, title: z.string().max(300) }),
  z.object({ type: z.literal("state"), state: z.enum(["expired", "failed"]) }),
  z.object({ type: z.literal("cancel") }),
  z.object({
    type: z.literal("picked"),
    kind: z.enum(["element", "area"]),
    path,
    title: z.string().max(300),
    selector: z.string().max(1000),
    label: z.string().max(300),
    text: z.string().max(1000),
    html: z.string().max(4096),
    styles: z.string().max(2048),
    elements: z.array(z.string().max(300)).max(12),
    rect: z.object({ x: place, y: place, width: extent, height: extent }),
    view: z.object({
      x: z.number(),
      y: z.number(),
      width: z.number(),
      height: z.number(),
    }),
    viewport_width: size,
    viewport_height: size,
  }),
]);
export type FrameMessage = z.infer<typeof message>;
export type Picked = Extract<FrameMessage, { type: "picked" }>;

export function frameMessage(data: unknown): FrameMessage | undefined {
  if (!data || typeof data !== "object" || !("bgit" in data)) return undefined;
  if (data.bgit !== "preview") return undefined;
  const found = message.safeParse(data);
  return found.success ? found.data : undefined;
}

/** The note the server takes, from a selection and what the member wrote. */
export const toNote = (picked: Picked, note: string): PageNote => ({
  note: note.trim(),
  kind: picked.kind,
  path: picked.path,
  title: picked.title,
  selector: picked.selector,
  label: picked.label,
  text: picked.text,
  html: picked.html,
  styles: picked.styles,
  elements: picked.elements,
  rect: picked.rect,
  viewport_width: picked.viewport_width,
  viewport_height: picked.viewport_height,
});

/** The numbered pins the picker draws. */
export const pins = (notes: readonly PageNote[]) =>
  notes.map(({ path, selector, kind, rect }, i) => ({
    number: i + 1,
    path,
    selector: selector ?? "",
    kind,
    rect: { x: rect.x, y: rect.y },
  }));

export const noteTooLong = (text: string) =>
  new TextEncoder().encode(text.trim()).length > MAX_NOTE;

/**
 * What someone typed into the address box, as a path of the site; `undefined`
 * for another site's address.
 */
export function sitePath(input: string, site: string) {
  const text = input.trim();
  if (!text) return "/";
  const base = new URL(site);
  const address =
    /^[a-z][a-z+.-]*:/i.test(text) || text.startsWith("/") ? text : "/" + text;
  if (!URL.canParse(address, base)) return undefined;
  const url = new URL(address, base);
  return url.host === base.host ? url.pathname + url.search : undefined;
}

/** How a page of `width` px is shown in a pane: its size and its scale. */
export function fitFrame(
  pane: { width: number; height: number },
  width: number | undefined,
) {
  if (!width || pane.width <= 0) return { ...pane, scale: 1 };
  const scale = Math.min(1, pane.width / width);
  return { width, height: Math.round(pane.height / scale), scale };
}
