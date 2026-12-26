"use client";
import {
  useCallback,
  useEffect,
  useId,
  useImperativeHandle,
  useRef,
  useState,
  type ReactNode,
  type Ref,
} from "react";
import Link from "next/link";
import {
  ArrowLeft,
  ArrowRight,
  Camera,
  ExternalLink,
  Globe,
  Maximize2,
  Minimize2,
  Monitor,
  MousePointer2,
  MousePointerClick,
  RotateCw,
  Smartphone,
  SquareDashedMousePointer,
  Tablet,
  X,
  type LucideIcon,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import type { Project } from "@/features/issues/model";
import { describeFailure } from "@/features/shared/form";
import { api, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  aiSettingsLink,
  canConfigureAi,
  type ProjectAiSettings,
} from "./model";
import {
  DEVICES,
  fitFrame,
  frameMessage,
  isDevice,
  MAX_NOTES,
  noteTooLong,
  pins,
  sitePath,
  toNote,
  type Device,
  type PageNote,
  type Picked,
  type PreviewMode,
} from "./preview-model";

export type PreviewHandle = { reload: () => void };

const DEVICE = "bgit.ai-preview.device";
const DEVICE_ICON: Record<Device, LucideIcon> = {
  fit: Maximize2,
  desktop: Monitor,
  tablet: Tablet,
  phone: Smartphone,
};
const MODES: { mode: PreviewMode; label: string; icon: LucideIcon }[] = [
  { mode: "browse", label: "Browse", icon: MousePointer2 },
  { mode: "element", label: "Select element", icon: MousePointerClick },
  { mode: "area", label: "Select area", icon: SquareDashedMousePointer },
];

function storedDevice(): Device {
  try {
    const value = localStorage.getItem(DEVICE);
    if (isDevice(value)) return value;
  } catch {
    // Private browsing.
  }
  return typeof window !== "undefined" && window.innerWidth < 1024
    ? "fit"
    : "desktop";
}

type Session =
  | { state: "opening" }
  | { state: "open"; access: Models["AiPreview"]; src: string }
  | { state: "failed"; error: unknown };

/**
 * The project's site in a frame: use it like any browser, or select elements
 * and areas and say what should change there. The frame shows the site through
 * the project's preview host, never through BGit's own origin.
 */
export function Preview({
  project,
  settings,
  notes,
  onNote,
  onFiles,
  onClose,
  expanded,
  onExpand,
  handle,
  className,
}: {
  project: Project;
  settings: ProjectAiSettings;
  notes: PageNote[];
  onNote: (note: PageNote) => void;
  onFiles: (files: File[]) => void;
  onClose: () => void;
  /** Whether the chat is hidden to give the site the whole width. */
  expanded: boolean;
  onExpand: (expanded: boolean) => void;
  handle: Ref<PreviewHandle>;
  className?: string;
}) {
  const site = settings.site_url;
  return (
    <section
      aria-label="Site preview"
      className={cn("flex min-h-0 min-w-0 flex-col", className)}
    >
      {site && settings.preview_available ? (
        <Frame
          key={site}
          project={project}
          site={site}
          notes={notes}
          onNote={onNote}
          onFiles={onFiles}
          onClose={onClose}
          expanded={expanded}
          onExpand={onExpand}
          handle={handle}
        />
      ) : (
        <div className="grid flex-1 content-center justify-items-center gap-3 p-6 text-center">
          <Globe size={32} className="text-accent" aria-hidden />
          <h2 className="text-lg font-semibold">
            {settings.preview_available
              ? "Which site belongs to this project?"
              : "No preview on this instance"}
          </h2>
          <p className="max-w-md text-muted">
            {settings.preview_available
              ? canConfigureAi(project)
                ? "Set the site’s address, and it opens here. You can then point at what should change."
                : "A Maintainer can set the site’s address in Settings → AI."
              : "An administrator has to set up a preview host first (BIGIT__PREVIEW__HOST)."}
          </p>
          <div className="flex flex-wrap justify-center gap-2">
            {settings.preview_available && canConfigureAi(project) && (
              <Button asChild>
                <Link href={aiSettingsLink(project)}>Set the site address</Link>
              </Button>
            )}
            <Button type="button" variant="outline" onClick={onClose}>
              Close
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}

function Frame({
  project,
  site,
  notes,
  onNote,
  onFiles,
  onClose,
  expanded,
  onExpand,
  handle,
}: {
  project: Project;
  site: string;
  notes: PageNote[];
  onNote: (note: PageNote) => void;
  onFiles: (files: File[]) => void;
  onClose: () => void;
  expanded: boolean;
  onExpand: (expanded: boolean) => void;
  handle: Ref<PreviewHandle>;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const pane = useRef<HTMLDivElement>(null);
  const [session, setSession] = useState<Session>({ state: "opening" });
  const [mode, setMode] = useState<PreviewMode>("browse");
  // The frame is shown only after hydration, so the browser can be asked.
  const [device, setDevice] = useState<Device>(storedDevice);
  const [box, setBox] = useState({ width: 0, height: 0 });
  const [page, setPage] = useState("");
  const [address, setAddress] = useState<string>();
  const [picked, setPicked] = useState<Picked>();
  /** The page's picker answered; until then the frame may show anything. */
  const [ready, setReady] = useState(false);
  const [silent, setSilent] = useState(false);
  const opened = useRef(0);
  /** When the page's picker last spoke. */
  const heard = useRef(0);
  const origin = session.state === "open" ? session.access.origin : undefined;

  const open = useCallback(
    async (path?: string) => {
      opened.current = Date.now();
      setReady(false);
      setSilent(false);
      try {
        const access = await read(
          api.POST("/api/v1/projects/{id}/ai/preview", {
            params: { path: { id: String(project.id) } },
          }),
        );
        const src = path
          ? access.url + "&to=" + encodeURIComponent(path)
          : access.url;
        setSession({ state: "open", access, src });
      } catch (error) {
        setSession({ state: "failed", error });
      }
    },
    [project.id],
  );
  useEffect(() => {
    void open();
  }, [open]);

  const tell = useCallback(
    (type: string, data?: object) => {
      if (origin)
        frame.current?.contentWindow?.postMessage(
          { bgit: "chat", type, ...data },
          origin,
        );
    },
    [origin],
  );
  useEffect(() => {
    if (ready) tell("mode", { mode });
  }, [ready, mode, tell]);
  useEffect(() => {
    if (ready) tell("marks", { marks: pins(notes) });
  }, [ready, notes, tell]);

  useEffect(() => {
    const listen = (event: MessageEvent) => {
      if (
        !origin ||
        event.origin !== origin ||
        event.source !== frame.current?.contentWindow
      )
        return;
      const data = frameMessage(event.data);
      if (!data) return;
      heard.current = Date.now();
      if (data.type === "ready" || data.type === "page") {
        if (data.type === "ready") {
          setPicked(undefined);
          // A new document: it knows neither the mode nor the notes.
          tell("mode", { mode });
          tell("marks", { marks: pins(notes) });
        }
        setReady(true);
        setSilent(false);
        setPage(data.path);
        setAddress(undefined);
      } else if (data.type === "cancel") {
        setPicked(undefined);
        setMode("browse");
      } else if (data.type === "picked") {
        if (notes.length >= MAX_NOTES)
          toast.error(
            "A message can carry " +
              String(MAX_NOTES) +
              " notes. Send them first.",
          );
        else setPicked(data);
      } else if (
        data.state === "expired" &&
        // Not in circles, if a browser keeps no cookie for the preview.
        Date.now() - opened.current > 5000
      )
        void open(page || undefined);
    };
    window.addEventListener("message", listen);
    return () => {
      window.removeEventListener("message", listen);
    };
  }, [origin, mode, notes, page, open, tell]);

  useEffect(() => {
    const node = pane.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect;
      // Hidden (another tab is shown): keep the last size.
      if (width > 0)
        setBox({ width: Math.floor(width), height: Math.floor(height) });
    });
    observer.observe(node);
    return () => {
      observer.disconnect();
    };
  }, []);

  const reload = useCallback(() => {
    if (ready) tell("reload");
    else void open(page || undefined);
  }, [ready, tell, open, page]);
  useImperativeHandle(handle, () => ({ reload }), [reload]);

  const view = fitFrame(box, DEVICES[device].width);
  const DeviceIcon = DEVICE_ICON[device];
  const outside = new URL(page || "/", site).toString();

  async function screenshot() {
    try {
      const file = await capture(frame.current);
      if (file) onFiles([file]);
    } catch (error) {
      // Closing the browser's question is an answer, not a failure.
      if (!(error instanceof DOMException && error.name === "NotAllowedError"))
        toast.error("The screenshot could not be taken.");
    }
  }

  return (
    <>
      <div className="flex min-w-0 flex-wrap items-center gap-1 border-b border-line px-2 py-1.5">
        <Tool
          label="Back"
          icon={ArrowLeft}
          disabled={!ready}
          onClick={() => {
            tell("back");
          }}
        />
        <Tool
          label="Forward"
          icon={ArrowRight}
          disabled={!ready}
          className="max-sm:hidden"
          onClick={() => {
            tell("forward");
          }}
        />
        <Tool label="Reload the page" icon={RotateCw} onClick={reload} />
        <form
          method="post"
          className="min-w-24 flex-1"
          onSubmit={(event) => {
            event.preventDefault();
            const to = sitePath(address ?? page, site);
            if (to === undefined)
              toast.error("The preview shows only pages of " + site);
            else if (ready) tell("go", { path: to });
            else void open(to);
          }}
        >
          <Input
            aria-label="Page of the site"
            value={address ?? page}
            placeholder="/"
            spellCheck={false}
            autoCapitalize="off"
            className="h-9 font-mono text-[13px]"
            onChange={(event) => {
              setAddress(event.target.value);
            }}
          />
        </form>
        <div
          role="group"
          aria-label="Mode"
          className="flex shrink-0 rounded-lg border border-line p-0.5"
        >
          {MODES.map(({ mode: value, label, icon: Icon }) => (
            <button
              key={value}
              type="button"
              aria-label={label}
              title={label}
              aria-pressed={mode === value}
              disabled={!ready}
              className={cn(
                "flex h-8 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-sm font-medium disabled:cursor-not-allowed disabled:opacity-60",
                mode === value
                  ? "bg-indigo-600 text-white"
                  : "hover:bg-zinc-100 dark:hover:bg-zinc-800",
              )}
              onClick={() => {
                setMode(value);
                if (value === "browse") setPicked(undefined);
              }}
            >
              <Icon size={16} aria-hidden />
            </button>
          ))}
        </div>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-9 shrink-0"
              aria-label={"Screen size: " + DEVICES[device].label}
              title="Screen size"
            >
              <DeviceIcon />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuRadioGroup
              value={device}
              onValueChange={(value) => {
                if (!isDevice(value)) return;
                setDevice(value);
                setPicked(undefined);
                try {
                  localStorage.setItem(DEVICE, value);
                } catch {
                  // Private browsing: it holds for this page only.
                }
              }}
            >
              {Object.entries(DEVICES).map(([value, { label, hint }]) => (
                <DropdownMenuRadioItem key={value} value={value} hint={hint}>
                  {label}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
          </DropdownMenuContent>
        </DropdownMenu>
        <Tool
          label="Attach a screenshot"
          icon={Camera}
          className="max-lg:hidden"
          onClick={() => void screenshot()}
        />
        <Button
          asChild
          variant="ghost"
          size="icon"
          className="size-9 shrink-0 max-sm:hidden"
        >
          <a
            href={outside}
            target="_blank"
            rel="noreferrer"
            aria-label="Open the site itself in a new tab"
            title="Open the site itself in a new tab"
          >
            <ExternalLink />
          </a>
        </Button>
        <Tool
          label={expanded ? "Show the chat" : "Use the whole width"}
          icon={expanded ? Minimize2 : Maximize2}
          className="max-lg:hidden"
          onClick={() => {
            onExpand(!expanded);
          }}
        />
        <Tool
          label="Close the preview"
          icon={X}
          className="max-sm:hidden"
          onClick={onClose}
        />
      </div>
      {mode !== "browse" && (
        <p className="border-b border-line bg-indigo-50 px-3 py-1.5 text-sm dark:bg-indigo-400/10">
          {mode === "element"
            ? "Select an element to say what should change there. Arrow keys move to its neighbours."
            : "Draw a box around the area you mean."}{" "}
          <span className="max-sm:hidden">Esc goes back to browsing.</span>
        </p>
      )}
      <div
        ref={pane}
        className="relative min-h-0 flex-1 overflow-hidden bg-zinc-100 dark:bg-zinc-950"
      >
        {session.state === "failed" ? (
          <Message>
            <p>{describeFailure(session.error)}</p>
            <Button type="button" variant="outline" onClick={() => void open()}>
              Try again
            </Button>
          </Message>
        ) : session.state === "opening" ? (
          <Message>
            <Loading />
          </Message>
        ) : (
          <iframe
            ref={frame}
            key={session.src}
            src={session.src}
            title={"Preview of " + site}
            // The page may do what it does in a tab, except take over BGit's.
            sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-popups-to-escape-sandbox allow-modals allow-downloads"
            allow="fullscreen; clipboard-write"
            className="absolute top-0 origin-top-left bg-white"
            style={{
              width: view.width || "100%",
              height: view.height || "100%",
              left: Math.max(
                0,
                Math.round((box.width - view.width * view.scale) / 2),
              ),
              transform:
                view.scale === 1
                  ? undefined
                  : "scale(" + String(view.scale) + ")",
            }}
            onLoad={() => {
              // Pages of other sites carry no picker (or refuse the frame).
              const loaded = Date.now();
              setTimeout(() => {
                if (heard.current > loaded - 1500) return;
                setReady(false);
                setSilent(true);
              }, 4000);
            }}
          />
        )}
        {session.state === "open" && silent && !ready && (
          <div className="absolute inset-x-3 top-3 flex flex-wrap items-center gap-3 rounded-lg border border-amber-600/30 bg-amber-50 p-3 text-sm text-amber-900 shadow dark:bg-amber-950 dark:text-amber-100">
            <p className="min-w-0 flex-1">
              This page does not answer, so nothing can be selected on it. It
              may have left the site.
            </p>
            <Button
              type="button"
              variant="outline"
              className="h-9"
              onClick={() => void open()}
            >
              Back to the site
            </Button>
          </div>
        )}
        {picked && (
          <NoteForm
            key={
              picked.selector +
              String(picked.rect.x) +
              "," +
              String(picked.rect.y)
            }
            picked={picked}
            number={notes.length + 1}
            place={{
              left:
                Math.max(0, (box.width - view.width * view.scale) / 2) +
                picked.view.x * view.scale,
              top: (picked.view.y + picked.view.height) * view.scale + 8,
              pane: box,
            }}
            onCancel={() => {
              setPicked(undefined);
              tell("clear");
            }}
            onAdd={(text) => {
              onNote(toNote(picked, text));
              setPicked(undefined);
              tell("clear");
            }}
          />
        )}
      </div>
    </>
  );
}

function Tool({
  label,
  icon: Icon,
  disabled,
  className,
  onClick,
}: {
  label: string;
  icon: LucideIcon;
  disabled?: boolean;
  className?: string;
  onClick: () => void;
}) {
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon"
      className={cn("size-9 shrink-0", className)}
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
    >
      <Icon />
    </Button>
  );
}

function Message({ children }: { children: ReactNode }) {
  return (
    <div className="grid h-full content-center justify-items-center gap-3 p-6 text-center">
      {children}
    </div>
  );
}

const FORM = { width: 320, height: 200 };

/** What should change at the selected place; written in BGit, never in the page. */
function NoteForm({
  picked,
  number,
  place,
  onAdd,
  onCancel,
}: {
  picked: Picked;
  number: number;
  place: {
    left: number;
    top: number;
    pane: { width: number; height: number };
  };
  onAdd: (text: string) => void;
  onCancel: () => void;
}) {
  const id = useId();
  const [text, setText] = useState("");
  const input = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    // The click was in the frame, which holds the focus.
    input.current?.focus();
  }, []);
  const long = noteTooLong(text);
  const add = () => {
    if (text.trim() && !long) onAdd(text);
  };
  const within = (value: number, room: number) =>
    Math.max(8, Math.min(value, room - 8));
  return (
    <form
      method="post"
      aria-label={"Note " + String(number)}
      className="absolute z-10 grid w-80 max-w-[calc(100%-1rem)] gap-2 rounded-xl border border-line bg-panel p-3 shadow-xl"
      style={{
        left: within(place.left, place.pane.width - FORM.width),
        top: within(place.top, place.pane.height - FORM.height),
      }}
      onSubmit={(event) => {
        event.preventDefault();
        add();
      }}
    >
      <label
        htmlFor={id}
        className="flex min-w-0 items-center gap-2 text-sm font-medium"
      >
        <Pin number={number} />
        <span className="shrink-0">What should change?</span>
      </label>
      <code
        className="truncate text-xs text-muted"
        title={picked.selector || picked.label}
      >
        {picked.label}
      </code>
      <textarea
        id={id}
        ref={input}
        value={text}
        rows={3}
        aria-invalid={long || undefined}
        className="field-sizing-content max-h-40 min-h-18 w-full resize-none rounded-lg border border-line bg-transparent px-2.5 py-2 text-base outline-none focus:border-accent sm:text-sm"
        onChange={(event) => {
          setText(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            onCancel();
          } else if (
            event.key === "Enter" &&
            !event.shiftKey &&
            !event.nativeEvent.isComposing
          ) {
            event.preventDefault();
            add();
          }
        }}
      />
      {long && (
        <p role="alert" className="text-sm text-red-700 dark:text-red-300">
          Shorten this note, or say the rest in the message.
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button
          type="button"
          variant="ghost"
          className="h-9 px-3"
          onClick={onCancel}
        >
          Cancel
        </Button>
        <Button
          type="submit"
          className="h-9 px-3"
          disabled={!text.trim() || long}
        >
          Add note
        </Button>
      </div>
    </form>
  );
}

export function Pin({ number }: { number: number }) {
  return (
    <span
      aria-hidden
      className="flex h-5 min-w-5 shrink-0 items-center justify-center rounded-full rounded-bl-xs bg-indigo-600 px-1 text-xs font-bold text-white"
    >
      {number}
    </span>
  );
}

/**
 * A picture of the frame. Only the browser can take it, and it asks first; when
 * the member shares this tab, the picture is cut to the site.
 */
async function capture(frame: HTMLIFrameElement | null) {
  if (!frame || !("getDisplayMedia" in navigator.mediaDevices)) {
    toast.error("This browser can’t take screenshots. Paste one instead.");
    return undefined;
  }
  const wanted: DisplayMediaStreamOptions & { preferCurrentTab?: boolean } = {
    video: true,
    audio: false,
    preferCurrentTab: true,
  };
  const stream = await navigator.mediaDevices.getDisplayMedia(wanted);
  try {
    const video = document.createElement("video");
    video.muted = true;
    video.srcObject = stream;
    await video.play();
    // The browser's question is still fading out in the first frames.
    await new Promise((resolve) => setTimeout(resolve, 400));
    const { videoWidth: width, videoHeight: height } = video;
    const ratio = width / window.innerWidth;
    const tab =
      stream.getVideoTracks()[0]?.getSettings().displaySurface === "browser" &&
      Math.abs(height / window.innerHeight - ratio) < 0.05;
    const pane = (frame.parentElement ?? frame).getBoundingClientRect();
    const cut = tab
      ? {
          x: pane.x * ratio,
          y: pane.y * ratio,
          width: pane.width * ratio,
          height: pane.height * ratio,
        }
      : { x: 0, y: 0, width, height };
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(cut.width);
    canvas.height = Math.round(cut.height);
    canvas
      .getContext("2d")
      ?.drawImage(
        video,
        cut.x,
        cut.y,
        cut.width,
        cut.height,
        0,
        0,
        canvas.width,
        canvas.height,
      );
    const blob = await new Promise<Blob | null>((resolve) => {
      canvas.toBlob(resolve, "image/png");
    });
    return blob
      ? new File([blob], "site-screenshot.png", { type: "image/png" })
      : undefined;
  } finally {
    for (const track of stream.getTracks()) track.stop();
  }
}
