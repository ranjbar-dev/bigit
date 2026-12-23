"use client";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, failure } from "@/lib/api/client";
import { LogModel } from "./log";

const SLICE = 1024 * 1024;

type TraceState = {
  version: number;
  loaded: number;
  size: number;
  complete: boolean;
  truncated: boolean;
  error?: unknown;
};

/**
 * Loads a job log in 1 MiB slices from offset 0 and tails it: `more()` reads
 * from the current offset until it has caught up (called on `trace` events
 * from the event stream, never on a timer). Only one read runs at a time; a
 * `more()` during a read schedules one more pass.
 *
 * `from`: start at this byte (a preview of the end); the line it cuts is dropped.
 */
export function useTrace(project: { id: number }, job: number, from = 0) {
  const model = useRef<LogModel>(null);
  model.current ??= new LogModel();
  const offset = useRef(from);
  const cut = useRef(from > 0);
  const running = useRef(false);
  const again = useRef(false);
  const alive = useRef(true);
  const [state, setState] = useState<TraceState>({
    version: 0,
    loaded: 0,
    size: 0,
    complete: false,
    truncated: false,
  });

  const repeat = useCallback(() => again.current && alive.current, []);
  const pump = useCallback(async () => {
    const log = model.current;
    if (!log) return;
    if (running.current) {
      again.current = true;
      return;
    }
    running.current = true;
    try {
      do {
        again.current = false;
        for (;;) {
          const { response, data, error } = await api.GET(
            "/api/v1/projects/{id}/jobs/{job_id}/trace",
            {
              params: {
                path: { id: String(project.id), job_id: job },
                query: { offset: offset.current, limit: SLICE },
              },
            },
          );
          if (!alive.current) return;
          if (!response.ok || !data) throw failure(response, error);
          let content = data.content;
          if (cut.current && content) {
            const newline = content.indexOf("\n");
            content = newline < 0 ? "" : content.slice(newline + 1);
            cut.current = newline < 0;
          }
          log.append(content);
          const progressed = data.next_offset > offset.current;
          offset.current = data.next_offset;
          const stored = data.truncated
            ? Math.min(data.size, 16 * 1024 * 1024)
            : data.size;
          const caughtUp = offset.current >= stored || !progressed;
          if (caughtUp && data.complete) log.finish();
          setState({
            version: log.version,
            loaded: offset.current,
            size: data.size,
            complete: data.complete && caughtUp,
            truncated: data.truncated,
          });
          if (caughtUp) break;
        }
      } while (repeat());
    } catch (error) {
      if (alive.current) setState((current) => ({ ...current, error }));
    } finally {
      running.current = false;
    }
  }, [project.id, job, repeat]);

  useEffect(() => {
    alive.current = true;
    void pump();
    return () => {
      alive.current = false;
    };
  }, [pump]);

  return { model: model.current, ...state, more: pump };
}

/** Every slice of a log, concatenated (for the raw view and download). */
export async function readWholeTrace(project: { id: number }, job: number) {
  let offset = 0;
  const parts: string[] = [];
  for (let i = 0; i < 64; i++) {
    const { response, data, error } = await api.GET(
      "/api/v1/projects/{id}/jobs/{job_id}/trace",
      {
        params: {
          path: { id: String(project.id), job_id: job },
          query: { offset, limit: SLICE },
        },
      },
    );
    if (!response.ok || !data) throw failure(response, error);
    parts.push(data.content);
    if (data.next_offset <= offset) break;
    offset = data.next_offset;
    const stored = data.truncated
      ? Math.min(data.size, 16 * 1024 * 1024)
      : data.size;
    if (offset >= stored)
      return { text: parts.join(""), truncated: data.truncated };
  }
  return { text: parts.join(""), truncated: false };
}
