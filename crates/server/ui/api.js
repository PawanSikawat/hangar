// The API client. Every request that changes something carries `X-Hangar: 1`
// (the server refuses it otherwise; see crates/server/src/guard.rs).

export class ApiError extends Error {
  constructor(status, message) {
    super(message || `HTTP ${status}`);
    this.status = status;
  }
}

export async function api(path, { method = "GET", body } = {}) {
  const headers = {};
  if (method !== "GET") headers["X-Hangar"] = "1";
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const resp = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  if (resp.status === 204) return null;
  const text = await resp.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = null; }
  if (!resp.ok) throw new ApiError(resp.status, (data && data.error) || text || resp.statusText);
  return data;
}

export const post = (path, body) => api(path, { method: "POST", body });
export const patchJson = (path, body) => api(path, { method: "PATCH", body });
export const del = (path) => api(path, { method: "DELETE" });
export const put = (path, body) => api(path, { method: "PUT", body });
