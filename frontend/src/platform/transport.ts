import type { ErrorResponse } from '../generated/ErrorResponse';
import { getNativeApiTransportBootstrap } from './native';

declare const __AXIAL_WEB_API_BASE__: string;
declare const __AXIAL_TEST_API_CAPABILITY__: string;

const API_PATH = '/api/v1';
const WEB_API_BASE = normalizeApiBaseUrl(__AXIAL_WEB_API_BASE__ ?? '');

let apiBaseUrl = WEB_API_BASE;
let apiCapability = __AXIAL_TEST_API_CAPABILITY__.trim();
let mediaTicket = '';
/** Advances whenever resource addresses change, so memoised ones are rebuilt. */
export let mediaTicketEpoch = 0;
let mediaTicketRefreshAt = 0;
let mediaTicketRefreshTimer: number | undefined;
let mediaTicketRefreshPromise: Promise<void> | null = null;
let nativeTransport = false;
let transportRecoveryPromise: Promise<void> | null = null;
let apiBaseInitialized = false;
let apiBaseInitPromise: Promise<void> | null = null;

export let API = `${apiBaseUrl}${API_PATH}`;

export async function initializeApiBase(): Promise<void> {
  if (apiBaseInitialized) return;
  if (apiBaseInitPromise) return apiBaseInitPromise;

  apiBaseInitPromise = resolveApiBase();
  try {
    await apiBaseInitPromise;
  } catch (error) {
    apiBaseInitPromise = null;
    throw error;
  }
}

async function resolveApiBase(): Promise<void> {
  const native = await getNativeApiTransportBootstrap();
  nativeTransport = native !== null;
  if (native) {
    setApiBaseUrl(native.base_url);
    apiCapability = native.capability.trim();
  } else {
    setApiBaseUrl(__AXIAL_WEB_API_BASE__ ?? '');
    apiCapability = __AXIAL_TEST_API_CAPABILITY__.trim();
    if (!apiCapability && !__AXIAL_MOCK_API__) {
      const response = await fetch(apiUrl('/transport/bootstrap'), { method: 'POST', redirect: 'error' });
      const bootstrap = await decode<{ base_url: string; capability: string }>(response);
      setApiBaseUrl(bootstrap.base_url);
      apiCapability = bootstrap.capability.trim();
    }
  }
  if (!__AXIAL_MOCK_API__) {
    requireApiCapability();
    if (typeof window !== 'undefined') await refreshMediaTicketNow();
  }
  apiBaseInitialized = true;
}

export function setApiBaseUrl(baseUrl: string): void {
  apiBaseUrl = normalizeApiBaseUrl(baseUrl);
  API = `${apiBaseUrl}${API_PATH}`;
}

export function apiUrl(path: string): string {
  return `${API}${path.startsWith('/') ? path : `/${path}`}`;
}

export function apiResourceUrl(path: string): string {
  const trimmed = path.trim();
  if (isAbsoluteLikeUrl(trimmed)) {
    const apiPath = apiOwnedResourcePath(trimmed);
    if (apiPath !== null) return withMediaTicket(apiPath ? apiUrl(apiPath) : API);
    return 'about:blank';
  }
  if (trimmed === API_PATH) return withMediaTicket(API);
  if (trimmed.startsWith(`${API_PATH}/`)) return withMediaTicket(apiUrl(trimmed.slice(API_PATH.length)));
  return withMediaTicket(apiUrl(trimmed));
}

export async function apiEventSourceUrl(path: string): Promise<string> {
  await initializeApiBase();
  const target = apiPath(path);
  const grant = await mintTicket('stream', target);
  return appendTicket(`${apiBaseUrl}${target}`, grant.ticket);
}

export interface ApiError extends Error {
  name: 'ApiError';
  status: number;
  statusText: string;
  payload?: unknown;
}

export function isApiError(error: unknown): error is ApiError {
  return error instanceof Error && error.name === 'ApiError' && typeof (error as Partial<ApiError>).status === 'number';
}

export type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

/** Reads that the local API can only answer once the internet has. */
const ONLINE =
  /^\/(?:update$|skin\/lookup|content\/(?:search|item|plan|compatibility|modpack\/(?:target|files))|instances\/(?:create-view|setup\/plan|[^/]+\/content\/(?:art|updates)))/;
const ONLINE_AT_ONCE = 3;
let onlineNow = 0;
const onlineNext: (() => void)[] = [];

/**
 * A window opens at most six connections to the local API. When the internet stays silent, what waits for it would
 * hold them all, and Play would wait too. So only a few of these run at once.
 */
async function online<T>(run: () => Promise<T>): Promise<T> {
  if (onlineNow < ONLINE_AT_ONCE) onlineNow += 1;
  else await new Promise<void>((resolve) => onlineNext.push(resolve));
  try {
    return await run();
  } finally {
    // The next one takes over this place.
    const next = onlineNext.shift();
    if (next) next();
    else onlineNow -= 1;
  }
}

/** A JSON command or read. The response is the generated wire type the route returns. */
export async function request<T>(method: Method, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  if (__AXIAL_MOCK_API__) {
    const { mockApi } = await import('./mock');
    return (await mockApi(method, path, body)) as T;
  }
  const init: RequestInit = { method, signal };
  if (body !== undefined) {
    init.headers = { 'Content-Type': 'application/json' };
    init.body = JSON.stringify(body);
  }
  const answer = async (): Promise<T> => decode<T>(await apiFetch(apiUrl(path), init));
  return ONLINE.test(path) ? online(answer) : answer();
}

/** A command whose body is a file rather than JSON. */
export async function send<T>(method: Method, path: string, body: Blob, contentType: string): Promise<T> {
  if (__AXIAL_MOCK_API__) {
    const { mockApi } = await import('./mock');
    return (await mockApi(method, path, body)) as T;
  }
  return decode<T>(await apiFetch(apiUrl(path), { method, headers: { 'Content-Type': contentType }, body }));
}

/** A file that the desktop app picked. The local API reads it, so a large one never comes here. */
export interface PickedFile {
  name: string;
  picked: string;
}

export type ContentFile = File | PickedFile;

export function sendContentFile<T>(path: string, file: ContentFile): Promise<T> {
  const query = new URLSearchParams({ name: file.name });
  if (file instanceof File) return send('POST', `${path}?${query}`, file, 'application/octet-stream');
  query.set('picked', file.picked);
  return request('POST', `${path}?${query}`);
}

/** The one decode step: a success body is the route's wire type, anything else is an `ApiError`. */
async function decode<T>(response: Response): Promise<T> {
  const payload = await readJsonPayload(response);
  if (!response.ok) throw new ApiRequestError(response, payload);
  return payload as T;
}

export async function apiFetch(input: string, init: RequestInit = {}): Promise<Response> {
  await initializeApiBase();
  if (__AXIAL_MOCK_API__) return fetch(input, init);
  if (!__AXIAL_MOCK_API__ && typeof window !== 'undefined' && Date.now() >= mediaTicketRefreshAt) {
    await refreshMediaTicket();
  }
  const target = new URL(input, browserBaseUrl());
  const apiOrigin = new URL(API, browserBaseUrl());
  if (target.origin !== apiOrigin.origin || !target.pathname.startsWith(`${API_PATH}/`)) {
    throw new Error('Authenticated API fetch target is outside the local API.');
  }
  const headers = new Headers(init.headers);
  headers.set('X-Axial-Capability', requireApiCapability());
  let response = await fetch(input, { ...init, headers, redirect: 'error' });
  const readOnly = ['GET', 'HEAD'].includes((init.method ?? 'GET').toUpperCase());
  if (response.status === 401 && readOnly && (await recoverBrowserTransport())) {
    headers.set('X-Axial-Capability', requireApiCapability());
    response = await fetch(input, { ...init, headers, redirect: 'error' });
  }
  return response;
}

interface TicketGrant {
  ticket: string;
  expires_in_seconds: number;
}

async function refreshMediaTicket(): Promise<void> {
  if (mediaTicketRefreshPromise) return mediaTicketRefreshPromise;
  mediaTicketRefreshPromise = refreshMediaTicketNow();
  try {
    await mediaTicketRefreshPromise;
  } finally {
    mediaTicketRefreshPromise = null;
  }
}

async function refreshMediaTicketNow(): Promise<void> {
  const grant = await mintTicket('media');
  mediaTicket = grant.ticket;
  mediaTicketEpoch += 1;
  const refreshDelay = Math.max(1, grant.expires_in_seconds - 60) * 1000;
  mediaTicketRefreshAt = Date.now() + refreshDelay;
  if (typeof window !== 'undefined') {
    if (mediaTicketRefreshTimer !== undefined) window.clearTimeout(mediaTicketRefreshTimer);
    mediaTicketRefreshTimer = window.setTimeout(() => {
      void refreshMediaTicket().catch(() => {
        mediaTicket = '';
        mediaTicketRefreshAt = 0;
      });
    }, refreshDelay);
  }
}

async function mintTicket(audience: 'media' | 'stream', target?: string): Promise<TicketGrant> {
  let response = await fetch(apiUrl('/transport/tickets'), {
    method: 'POST',
    redirect: 'error',
    headers: {
      'Content-Type': 'application/json',
      'X-Axial-Capability': requireApiCapability(),
    },
    body: JSON.stringify(target === undefined ? { audience } : { audience, target }),
  });
  if (response.status === 401 && (await recoverBrowserTransport())) {
    response = await fetch(apiUrl('/transport/tickets'), {
      method: 'POST',
      redirect: 'error',
      headers: {
        'Content-Type': 'application/json',
        'X-Axial-Capability': requireApiCapability(),
      },
      body: JSON.stringify(target === undefined ? { audience } : { audience, target }),
    });
  }
  return decode<TicketGrant>(response);
}

async function recoverBrowserTransport(): Promise<boolean> {
  if (transportRecoveryPromise) {
    await transportRecoveryPromise;
    return true;
  }
  if (nativeTransport || __AXIAL_TEST_API_CAPABILITY__ || !apiBaseInitialized) return false;
  transportRecoveryPromise ??= (async () => {
    apiBaseInitialized = false;
    apiBaseInitPromise = null;
    apiCapability = '';
    mediaTicket = '';
    mediaTicketRefreshAt = 0;
    if (mediaTicketRefreshTimer !== undefined && typeof window !== 'undefined') {
      window.clearTimeout(mediaTicketRefreshTimer);
      mediaTicketRefreshTimer = undefined;
    }
    await initializeApiBase();
  })();
  try {
    await transportRecoveryPromise;
  } finally {
    transportRecoveryPromise = null;
  }
  return true;
}

function requireApiCapability(): string {
  if (!apiCapability) throw new Error('Local API capability is unavailable.');
  return apiCapability;
}

function withMediaTicket(url: string): string {
  if (__AXIAL_MOCK_API__) return url;
  if (!mediaTicket) return 'about:blank';
  const target = parseUrl(url);
  const base = parseUrl(API);
  if (!target || !base || target.origin !== base.origin || !target.pathname.startsWith(`${API_PATH}/`)) {
    return 'about:blank';
  }
  return appendTicket(url, mediaTicket);
}

function appendTicket(value: string, ticket: string): string {
  const url = new URL(value, browserBaseUrl());
  url.searchParams.set('axial_ticket', ticket);
  return url.href;
}

function apiPath(path: string): string {
  const normalized = path.startsWith('/') ? path : `/${path}`;
  const target = normalized.startsWith(`${API_PATH}/`) ? normalized : `${API_PATH}${normalized}`;
  if (target.includes('?') || target.includes('#') || target.includes('\\') || target.includes('://')) {
    throw new Error('API event target must be a local path without a query.');
  }
  return target;
}

function normalizeApiBaseUrl(baseUrl: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, '');
  const base = trimmed.endsWith(API_PATH) ? trimmed.slice(0, -API_PATH.length) : trimmed;
  if (!base) return '';
  const parsed = new URL(base);
  const loopback =
    parsed.hostname === 'localhost' || parsed.hostname === '[::1]' || /^127(?:\.\d{1,3}){3}$/.test(parsed.hostname);
  if (
    parsed.protocol !== 'http:' ||
    !loopback ||
    parsed.username ||
    parsed.password ||
    parsed.pathname !== '/' ||
    parsed.search ||
    parsed.hash
  ) {
    throw new Error('API base URL must be a loopback HTTP origin.');
  }
  return parsed.origin;
}

function isAbsoluteLikeUrl(value: string): boolean {
  return /^[a-z][a-z\d+\-.]*:/i.test(value) || value.startsWith('//');
}

function apiOwnedResourcePath(value: string): string | null {
  const currentApiUrl = parseUrl(API);
  const resourceUrl = parseUrl(value);
  if (!currentApiUrl || !resourceUrl) return null;
  if (resourceUrl.protocol !== currentApiUrl.protocol || resourceUrl.host !== currentApiUrl.host) return null;

  const apiPath = currentApiUrl.pathname.replace(/\/+$/, '');
  if (resourceUrl.pathname === apiPath) return '';
  if (!resourceUrl.pathname.startsWith(`${apiPath}/`)) return null;
  return `${resourceUrl.pathname.slice(apiPath.length)}${resourceUrl.search}${resourceUrl.hash}`;
}

function parseUrl(value: string): URL | null {
  try {
    return new URL(value, browserBaseUrl());
  } catch {
    return null;
  }
}

function browserBaseUrl(): string {
  if (typeof location !== 'undefined' && location.href) return location.href;
  return 'http://localhost/';
}

async function readJsonPayload(response: Response): Promise<unknown> {
  const text = await response.text();
  if (!text.trim()) return undefined;
  if (!response.ok && !looksJson(response, text)) return undefined;
  try {
    return JSON.parse(text);
  } catch (error) {
    if (response.ok) throw error;
    return undefined;
  }
}

function looksJson(response: Response, text: string): boolean {
  const contentType = response.headers.get('content-type') || '';
  if (contentType.toLowerCase().includes('json')) return true;
  return /^[\[{]/.test(text.trim());
}

class ApiRequestError extends Error implements ApiError {
  readonly name = 'ApiError';
  readonly status: number;
  readonly statusText: string;
  readonly payload?: unknown;

  constructor(response: Response, payload: unknown) {
    super(apiErrorMessage(response, payload));
    this.status = response.status;
    this.statusText = response.statusText;
    if (payload !== undefined) this.payload = payload;
  }
}

function apiErrorMessage(response: Response, payload: unknown): string {
  if (isErrorPayload(payload)) return boundedErrorMessage(payload.error);
  const statusText = response.statusText.trim();
  return boundedErrorMessage(`Request failed with HTTP ${response.status}${statusText ? ` ${statusText}` : ''}`);
}

function isErrorPayload(payload: unknown): payload is ErrorResponse {
  return (
    typeof payload === 'object' &&
    payload !== null &&
    typeof (payload as Partial<ErrorResponse>).error === 'string' &&
    (payload as ErrorResponse).error.trim().length > 0
  );
}

function boundedErrorMessage(value: string): string {
  const normalized = value.trim().replace(/\s+/g, ' ');
  return normalized.length > 180 ? `${normalized.slice(0, 177)}...` : normalized;
}
