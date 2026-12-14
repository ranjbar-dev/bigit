import {
  createServer,
  request as httpRequest,
  type IncomingMessage,
  type Server,
  type ServerResponse,
} from "node:http";
import type { AddressInfo } from "node:net";

/**
 * A fake GitLab instance for the import gate: the part of the REST API v4
 * that BiGit's importer reads (crates/bigit-server/src/imports/gitlab.rs) and
 * the project's repository over smart HTTP.
 *
 * - API requests must carry `Authorization: Bearer <token>`; anything else is
 *   answered 401, as GitLab does.
 * - Lists are paginated with GitLab's headers (`x-page`, `x-next-page`,
 *   `x-total`, ...) at `pageSize` items per page whatever `per_page` asks, so
 *   the importer has to follow `x-next-page`.
 * - Git requests (`/<path>.git/...`) need Basic credentials whose password is
 *   the same token; they are relayed to a real repository (`upstream`), with
 *   the upstream's own credentials swapped in. Only upload-pack (fetch) is
 *   relayed.
 */
export type GitlabUser = { id: number; username: string; public_email?: string };

export type GitlabNote = {
  body: string;
  author: GitlabUser;
  system?: boolean;
  created_at: string;
  updated_at: string;
};

export type GitlabData = {
  project: { id: number; path_with_namespace: string; default_branch: string };
  users: GitlabUser[];
  labels: { id: number; name: string; color: string; description: string }[];
  milestones: {
    id: number;
    iid: number;
    title: string;
    description: string;
    state: "active" | "closed";
    start_date: string | null;
    due_date: string | null;
    created_at: string;
    updated_at: string;
  }[];
  issues: Record<string, unknown>[];
  merge_requests: Record<string, unknown>[];
  /** Discussions by `issues/<iid>` or `merge_requests/<iid>`. */
  discussions: Record<string, { individual_note: boolean; notes: GitlabNote[] }[]>;
};

export type Upstream = {
  /** e.g. `http://127.0.0.1:8080` */
  origin: string;
  /** The repository path below the origin, without `.git`. */
  path: string;
  /** The upstream's `Authorization` header value. */
  authorization: string;
};

export type FakeGitlab = {
  port: number;
  /** Every request: method, path with query, and whether it was authorized. */
  log: { method: string; url: string; authorized: boolean }[];
  close: () => Promise<void>;
};

const API = "/api/v4";

function json(res: ServerResponse, status: number, body: unknown, headers: Record<string, string> = {}) {
  const text = JSON.stringify(body);
  res.writeHead(status, {
    "Content-Type": "application/json",
    "Content-Length": Buffer.byteLength(text),
    ...headers,
  });
  res.end(text);
}

function paginate(
  res: ServerResponse,
  url: URL,
  items: unknown[],
  pageSize: number,
) {
  const page = Math.max(1, Number(url.searchParams.get("page") ?? "1") || 1);
  const pages = Math.max(1, Math.ceil(items.length / pageSize));
  const slice = items.slice((page - 1) * pageSize, page * pageSize);
  json(res, 200, slice, {
    "x-page": String(page),
    "x-per-page": String(pageSize),
    "x-total": String(items.length),
    "x-total-pages": String(pages),
    "x-next-page": page < pages ? String(page + 1) : "",
    "x-prev-page": page > 1 ? String(page - 1) : "",
  });
}

function relay(
  req: IncomingMessage,
  res: ServerResponse,
  upstream: Upstream,
  rest: string,
  search: string,
) {
  const target = new URL(upstream.origin + "/" + upstream.path + ".git" + rest + search);
  const headers: Record<string, string> = { Authorization: upstream.authorization };
  for (const name of ["content-type", "accept", "content-encoding", "git-protocol", "user-agent"]) {
    const value = req.headers[name];
    if (typeof value === "string") headers[name] = value;
  }
  const out = httpRequest(
    target,
    { method: req.method, headers },
    (answer) => {
      const keep: Record<string, string> = {};
      for (const name of ["content-type", "cache-control", "content-encoding", "content-length"]) {
        const value = answer.headers[name];
        if (typeof value === "string") keep[name] = value;
      }
      res.writeHead(answer.statusCode ?? 502, keep);
      answer.pipe(res);
    },
  );
  out.on("error", () => {
    if (!res.headersSent) res.writeHead(502);
    res.end();
  });
  req.pipe(out);
}

export async function startFakeGitlab(options: {
  token: string;
  /** The host name BiGit uses to reach this server (for `http_url_to_repo`). */
  host: string;
  data: GitlabData;
  upstream: Upstream;
  pageSize?: number;
}): Promise<FakeGitlab> {
  const { token, data, upstream } = options;
  const pageSize = options.pageSize ?? 2;
  const log: FakeGitlab["log"] = [];
  let port = 0;
  const projectKeys = new Set([
    String(data.project.id),
    data.project.path_with_namespace,
  ]);

  const server: Server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://fake");
    const auth = req.headers.authorization ?? "";
    const path = url.pathname;

    // Git over smart HTTP: /<path>.git/info/refs and /<path>.git/git-upload-pack.
    const git = /^\/(.+)\.git(\/.*)$/.exec(path);
    if (git) {
      const [, repo, rest] = git;
      const basic = /^Basic (.+)$/.exec(auth)?.[1];
      const password = basic
        ? Buffer.from(basic, "base64").toString("utf8").split(":").slice(1).join(":")
        : "";
      const authorized = password === token;
      log.push({ method: req.method ?? "", url: path + url.search, authorized });
      if (!authorized) {
        res.writeHead(401, { "WWW-Authenticate": 'Basic realm="GitLab"' });
        res.end();
        return;
      }
      const fetchOnly =
        (rest === "/info/refs" && url.searchParams.get("service") === "git-upload-pack") ||
        (rest === "/git-upload-pack" && req.method === "POST");
      if (repo !== data.project.path_with_namespace || !fetchOnly) {
        res.writeHead(404);
        res.end();
        return;
      }
      relay(req, res, upstream, rest, url.search);
      return;
    }

    const authorized = auth === "Bearer " + token;
    log.push({ method: req.method ?? "", url: path + url.search, authorized });
    if (!path.startsWith(API + "/")) return json(res, 404, { message: "404 Not Found" });
    if (!authorized) return json(res, 401, { message: "401 Unauthorized" });
    if (req.method !== "GET") return json(res, 405, { message: "405 Method Not Allowed" });

    const user = /^\/api\/v4\/users\/(\d+)$/.exec(path);
    if (user) {
      const found = data.users.find((u) => String(u.id) === user[1]);
      if (!found) return json(res, 404, { message: "404 User Not Found" });
      return json(res, 200, {
        id: found.id,
        username: found.username,
        name: found.username,
        state: "active",
        public_email: found.public_email ?? "",
      });
    }

    const project = /^\/api\/v4\/projects\/([^/]+)(\/.*)?$/.exec(path);
    if (!project || !projectKeys.has(decodeURIComponent(project[1])))
      return json(res, 404, { message: "404 Project Not Found" });
    const sub = project[2] ?? "";
    if (sub === "")
      return json(res, 200, {
        id: data.project.id,
        path_with_namespace: data.project.path_with_namespace,
        default_branch: data.project.default_branch,
        http_url_to_repo:
          "http://" + options.host + ":" + String(port) + "/" + data.project.path_with_namespace + ".git",
      });
    if (sub === "/labels") return paginate(res, url, data.labels, pageSize);
    if (sub === "/milestones") return paginate(res, url, data.milestones, pageSize);
    if (sub === "/issues") return paginate(res, url, data.issues, pageSize);
    if (sub === "/merge_requests") return paginate(res, url, data.merge_requests, pageSize);
    const thread = /^\/(issues|merge_requests)\/(\d+)\/discussions$/.exec(sub);
    if (thread)
      return paginate(res, url, data.discussions[thread[1] + "/" + thread[2]] ?? [], pageSize);
    return json(res, 404, { message: "404 Not Found" });
  });

  await new Promise<void>((resolve) => server.listen(0, "0.0.0.0", resolve));
  port = (server.address() as AddressInfo).port;
  return {
    port,
    log,
    close: () => new Promise((resolve) => server.close(() => resolve())),
  };
}
