import { api, ApiError, token, type Bucket, type Check, type Incident, type Kind, type Monitor } from "./api.js";
import { $, h, svg } from "./dom.js";
import { ago, duration, interval, ms, percent, time } from "./format.js";

const REFRESH_MS = 15_000;

// ?range=1h in the url works too
const RANGES = {
  "1h": { hours: 1, buckets: 60 },
  "24h": { hours: 24, buckets: 48 },
  "7d": { hours: 168, buckets: 56 },
} as const;
type Range = keyof typeof RANGES;
const RANGE_KEY = "pulse.range";

function initialRange(): Range {
  const wanted = new URLSearchParams(location.search).get("range") ?? localStorage.getItem(RANGE_KEY);
  return wanted !== null && wanted in RANGES ? (wanted as Range) : "24h";
}
let range: Range = initialRange();

interface Row {
  monitor: Monitor;
  history: Bucket[];
}

let rows: Row[] = [];
let incidents: Incident[] = [];
let expanded: number | null = null;
let loadError: string | null = null;
let refreshTimer: number | undefined;

function statusLabel(m: Monitor): string {
  return { up: "Up", down: "Down", pending: "Waiting for first check", paused: "Paused" }[m.status];
}

function bucketClass(b: Bucket): string {
  if (b.total === 0) return "bar empty";
  if (b.ok === b.total) return "bar ok";
  if (b.ok === 0) return "bar fail";
  return "bar partial";
}

function uptimeBars(history: Bucket[]): HTMLElement {
  return h(
    "div",
    { class: "bars", "aria-hidden": "true" },
    ...history.map((b) => {
      const title =
        b.total === 0
          ? `${time(b.start)} · no data`
          : `${time(b.start)} · ${b.ok}/${b.total} ok${b.avg_latency_ms !== null ? ` · ${ms(b.avg_latency_ms)}` : ""}`;
      return h("span", { class: bucketClass(b), title });
    }),
  );
}

function sparkline(history: Bucket[]): Element {
  const points = history.map((b) => b.avg_latency_ms);
  const values = points.filter((p): p is number => p !== null);
  const width = 120;
  const height = 32;
  if (values.length < 2) return h("span", { class: "spark-empty" }, "-");

  const max = Math.max(...values) * 1.1;
  const step = width / (points.length - 1);
  let d = "";
  let pen = false;
  points.forEach((p, i) => {
    if (p === null) {
      pen = false;
      return;
    }
    const x = (i * step).toFixed(1);
    const y = (height - (p / max) * (height - 4) - 2).toFixed(1);
    d += `${pen ? "L" : "M"}${x},${y} `;
    pen = true;
  });

  return svg(
    "svg",
    { class: "spark", viewBox: `0 0 ${width} ${height}`, width, height, "aria-hidden": "true" },
    svg("path", { d, fill: "none", stroke: "currentColor", "stroke-width": 1.5, "stroke-linejoin": "round" }),
  );
}

async function act(fn: () => Promise<unknown>, button?: HTMLButtonElement): Promise<void> {
  if (button) button.disabled = true;
  try {
    await fn();
    await refresh();
  } catch (e) {
    handleError(e);
  } finally {
    if (button) button.disabled = false;
  }
}

function monitorRow({ monitor: m, history }: Row): HTMLElement {
  const open = expanded === m.id;

  const pause = h(
    "button",
    {
      class: "ghost",
      type: "button",
      on: {
        click: (e) => {
          e.stopPropagation();
          void act(() => api.update(m.id, { paused: !m.paused }), e.currentTarget as HTMLButtonElement);
        },
      },
    },
    m.paused ? "Resume" : "Pause",
  );

  const remove = h(
    "button",
    {
      class: "ghost danger",
      type: "button",
      on: {
        click: (e) => {
          e.stopPropagation();
          if (confirm(`Delete "${m.name}" and all of its history?`)) {
            void act(() => api.remove(m.id), e.currentTarget as HTMLButtonElement);
          }
        },
      },
    },
    "Delete",
  );

  const head = h(
    "button",
    {
      class: "row-head",
      type: "button",
      "aria-expanded": String(open),
      on: {
        click: () => {
          expanded = open ? null : m.id;
          render();
        },
      },
    },
    h("span", { class: `dot ${m.status}`, title: statusLabel(m) }),
    h(
      "span",
      { class: "name" },
      h("strong", {}, m.name),
      h("small", {}, `${m.kind.toUpperCase()} · ${m.target}`),
    ),
    h("span", { class: "metric" }, h("small", {}, "24h"), percent(m.uptime_24h)),
    h("span", { class: "metric hide-sm" }, h("small", {}, "latency"), ms(m.last_latency_ms)),
    h("span", { class: "hide-md latency" }, sparkline(history)),
  );

  return h(
    "li",
    { class: `monitor ${m.status}${open ? " open" : ""}` },
    head,
    uptimeBars(history),
    open && details(m, pause, remove),
  );
}

function details(m: Monitor, ...actions: HTMLElement[]): HTMLElement {
  const table = h("div", { class: "checks" }, h("p", { class: "muted" }, "Loading checks..."));
  api
    .checks(m.id)
    .then((checks) => table.replaceChildren(checksTable(checks)))
    .catch((e: unknown) => table.replaceChildren(h("p", { class: "error" }, String(e))));

  return h(
    "div",
    { class: "details" },
    h(
      "dl",
      {},
      h("div", {}, h("dt", {}, "Status"), h("dd", {}, statusLabel(m))),
      h("div", {}, h("dt", {}, "Checked"), h("dd", {}, `every ${interval(m.interval_secs)} · ${ago(m.last_check_at)}`)),
      h("div", {}, h("dt", {}, "Uptime 7d"), h("dd", {}, percent(m.uptime_7d))),
      m.keyword !== null && h("div", {}, h("dt", {}, "Keyword"), h("dd", {}, m.keyword)),
      m.last_error !== null && h("div", {}, h("dt", {}, "Last error"), h("dd", { class: "error" }, m.last_error)),
    ),
    table,
    h("div", { class: "actions" }, ...actions),
  );
}

function checksTable(checks: Check[]): HTMLElement {
  if (checks.length === 0) return h("p", { class: "muted" }, "No checks yet.");
  return h(
    "table",
    {},
    h("thead", {}, h("tr", {}, h("th", {}, "Time"), h("th", {}, "Result"), h("th", {}, "Latency"), h("th", {}, "Details"))),
    h(
      "tbody",
      {},
      ...checks.map((c) =>
        h(
          "tr",
          {},
          h("td", {}, time(c.ts)),
          h("td", { class: c.ok ? "ok-text" : "fail-text" }, c.ok ? "OK" : "Failed"),
          h("td", {}, ms(c.latency_ms)),
          h("td", { class: "muted" }, c.error ?? (c.status_code !== null ? `HTTP ${c.status_code}` : "")),
        ),
      ),
    ),
  );
}

function incidentList(): HTMLElement {
  if (incidents.length === 0) return h("p", { class: "muted" }, "No incidents. Nice.");
  const now = Date.now() / 1000;
  return h(
    "ul",
    { class: "incidents" },
    ...incidents.map((i) =>
      h(
        "li",
        {},
        h("span", { class: `dot ${i.ended_at === null ? "down" : "up"}` }),
        h("span", {}, h("strong", {}, i.monitor_name), h("small", {}, i.reason)),
        h(
          "span",
          { class: "muted right" },
          i.ended_at === null
            ? `ongoing · ${duration(now - i.started_at)}`
            : `${time(i.started_at)} · ${duration(i.ended_at - i.started_at)}`,
        ),
      ),
    ),
  );
}

function renderSummary(): void {
  const down = rows.filter((r) => r.monitor.status === "down").length;
  const active = rows.filter((r) => r.monitor.status !== "paused").length;
  const banner = $("#summary");
  banner.className = `summary ${loadError ? "error" : down ? "down" : "up"}`;
  if (loadError) banner.textContent = `Can't reach the Pulse server: ${loadError}`;
  else if (rows.length === 0) banner.textContent = "No monitors yet. Add your first one below.";
  else if (down) banner.textContent = `${down} of ${active} ${active === 1 ? "monitor is" : "monitors are"} down`;
  else banner.textContent = `All ${active} ${active === 1 ? "monitor is" : "monitors are"} up`;
  document.title = down ? `(${down} down) Pulse` : "Pulse";
}

function render(): void {
  renderSummary();
  $("#monitors").replaceChildren(...rows.map(monitorRow));
  $("#incidents").replaceChildren(incidentList());
  $("#updated").textContent = `updated ${new Date().toLocaleTimeString()}`;
}

async function refresh(): Promise<void> {
  try {
    const [monitors, recent] = await Promise.all([api.monitors(), api.incidents()]);
    const { hours, buckets } = RANGES[range];
    const histories = await Promise.all(
      monitors.map((m) => api.history(m.id, hours, buckets).catch(() => [] as Bucket[])),
    );
    rows = monitors.map((monitor, i) => ({ monitor, history: histories[i] }));
    incidents = recent;
    loadError = null;
  } catch (e) {
    loadError = e instanceof Error ? e.message : String(e);
  }
  render();
}

function schedule(): void {
  window.clearInterval(refreshTimer);
  refreshTimer = window.setInterval(() => {
    if (document.visibilityState === "visible") void refresh();
  }, REFRESH_MS);
}

function handleError(e: unknown): void {
  if (e instanceof ApiError && e.status === 401) {
    const t = prompt("This Pulse server needs a token for changes. Enter PULSE_TOKEN:", token.get());
    if (t !== null) token.set(t.trim());
    return;
  }
  alert(e instanceof Error ? e.message : String(e));
}

function setupRange(): void {
  const buttons = document.querySelectorAll<HTMLButtonElement>("#range button");
  const sync = () => buttons.forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.range === range)));
  buttons.forEach((b) =>
    b.addEventListener("click", () => {
      range = b.dataset.range as Range;
      localStorage.setItem(RANGE_KEY, range);
      sync();
      void refresh();
    }),
  );
  sync();
}

function setupForm(): void {
  const form = $("#add-form") as HTMLFormElement;
  const kind = form.elements.namedItem("kind") as HTMLSelectElement;
  const target = form.elements.namedItem("target") as HTMLInputElement;
  const keywordField = $("#keyword-field");

  const sync = () => {
    const isHttp = kind.value === "http";
    target.placeholder = isHttp ? "https://example.com" : "example.com:22";
    keywordField.hidden = !isHttp;
  };
  kind.addEventListener("change", sync);
  sync();

  form.addEventListener("submit", (e) => {
    e.preventDefault();
    const data = new FormData(form);
    const keyword = String(data.get("keyword") ?? "").trim();
    const submit = form.querySelector<HTMLButtonElement>("button[type=submit]") ?? undefined;
    void act(async () => {
      await api.create({
        name: String(data.get("name")).trim(),
        kind: data.get("kind") as Kind,
        target: String(data.get("target")).trim(),
        interval_secs: Number(data.get("interval")),
        keyword: kind.value === "http" && keyword ? keyword : undefined,
      });
      form.reset();
      sync();
    }, submit);
  });

  const testButton = $("#test-alert-button") as HTMLButtonElement;
  testButton.addEventListener("click", async () => {
    testButton.disabled = true;
    try {
      await api.testAlert();
      alert("Sent! Check your Discord channel.");
    } catch (e) {
      handleError(e);
    } finally {
      testButton.disabled = false;
    }
  });

  $("#token-button").addEventListener("click", () => {
    const t = prompt("API token (leave empty to remove):", token.get());
    if (t !== null) token.set(t.trim());
  });
}

setupForm();
setupRange();
void refresh();
schedule();
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") void refresh();
});
