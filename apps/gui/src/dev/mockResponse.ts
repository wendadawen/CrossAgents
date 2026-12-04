import type { HubResponse } from "../bridge";

export const json = (status: number, body?: unknown): HubResponse => ({ status, body: body === undefined ? "" : JSON.stringify(body) });
export const notFound = (what: string) => json(404, { error: { code: "not_found", message: `${what} not found` } });
