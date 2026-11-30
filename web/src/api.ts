
export type Kind = "http" | "tcp";
export type Status = "up" | "down" | "pending" | "paused";

export interface Monitor {
  id: number;
  name: string;
  kind: Kind;
  target: string;
  interval_secs: number;
  timeout_ms: number;
  expected_status: number | null;
  keyword: string | null;
  paused: boolean;
  created_at: number;
  status: Status;
  last_check_at: number | null;
  last_latency_ms: number | null;
  last_error: string | null;
  uptime_24h: number | null;
  uptime_7d: number | null;
}

export interface Check {
  id: number;
  ts: number;
  ok: boolean;
  latency_ms: number | null;
  status_code: number | null;
  error: string | null;
}

export interface Bucket {
  start: number;
  total: number;
  ok: number;
  avg_latency_ms: number | null;
}

export interface Incident {
  id: number;
  monitor_id: number;
  monitor_name: string;
  started_at: number;
  ended_at: number | null;
  reason: string;
}

export interface NewMonitor {
  name: string;
  kind: Kind;
  target: string;
  interval_secs?: number;
  keyword?: string;
}

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}

const TOKEN_KEY = "pulse.token";

export const token = {
  get: () => localStorage.getItem(TOKEN_KEY) ?? "",
  set: (t: string) => (t ? localStorage.setItem(TOKEN_KEY, t) : localStorage.removeItem(TOKEN_KEY)),
};

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const t = token.get();
  if (t) headers.Authorization = `Bearer ${t}`;

  const res = await fetch(path, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!res.ok) {
    let message = `${res.status} ${res.statusText}`;
    try {
      const data = (await res.json()) as { error?: string };
      if (data.error) message = data.error;
    } catch {
      // not JSON, keep the status text
    }
    throw new ApiError(res.status, message);
  }
  return res.status === 204 ? (undefined as T) : ((await res.json()) as T);
}

export const api = {
  monitors: () => request<Monitor[]>("GET", "/api/monitors"),
  create: (m: NewMonitor) => request<Monitor>("POST", "/api/monitors", m),
  update: (id: number, patch: Partial<Pick<Monitor, "name" | "paused" | "interval_secs">>) =>
    request<Monitor>("PATCH", `/api/monitors/${id}`, patch),
  remove: (id: number) => request<void>("DELETE", `/api/monitors/${id}`),
  checks: (id: number, limit = 20) => request<Check[]>("GET", `/api/monitors/${id}/checks?limit=${limit}`),
  history: (id: number, hours = 24, buckets = 48) =>
    request<Bucket[]>("GET", `/api/monitors/${id}/history?hours=${hours}&buckets=${buckets}`),
  incidents: (limit = 10) => request<Incident[]>("GET", `/api/incidents?limit=${limit}`),
  testAlert: () => request<{ ok: boolean }>("POST", "/api/alerts/test"),
};
