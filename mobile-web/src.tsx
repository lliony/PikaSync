/// <reference types="vite/client" />
import { render } from 'preact';
import { useEffect, useState, useRef, useMemo } from 'preact/hooks';
import { sha256 } from '@noble/hashes/sha2.js';
import { bytesToHex } from '@noble/hashes/utils.js';
import ArchiveWorker from './archive?worker&inline';
import './style.css';

const block = 4194304,
  sleep = (ms: number) => new Promise((r) => setTimeout(r, ms)),
  mb = (bytes: number) => (bytes / 1048576).toFixed(1),
  errorText = (e: unknown) =>
    e instanceof Error ? e.message : String(e).replace(/^Error:\s*/, '');

const MiB = 1024 * 1024;
const sizeText = (n: number) =>
  n < 1024
    ? n + ' B'
    : n < MiB
      ? (n / 1024).toFixed(1) + ' KB'
      : n < 1024 * MiB
        ? mb(n) + ' MB'
        : (n / (1024 * MiB)).toFixed(1) + ' GB';
let token = sessionStorage.token || '';
const secret = location.hash.slice(1);
history.replaceState(null, '', '/');

class HttpError extends Error {
  constructor(
    readonly status: number,
    readonly path: string,
    message: string,
  ) {
    super(message);
  }
}

type Preview = { blob: Blob; tag: string };
const originals = new Map<string, Preview & { clear: () => void }>();
function cachePreview(id: string, blob: Blob, tag: string, clear: () => void) {
  originals.delete(id);
  originals.set(id, { blob, tag, clear });
  let total = 0;
  for (const entry of originals.values()) total += entry.blob.size;
  for (const [key, entry] of originals) {
    if (total <= 48 * MiB) break;
    originals.delete(key);
    total -= entry.blob.size;
    entry.clear();
  }
}

async function request(
  path: string,
  method = 'GET',
  data?: unknown,
  signal?: AbortSignal,
  key?: string,
  cached?: Preview,
) {
  const binary = data instanceof Blob;
  const r = await fetch('/api/v1' + path, {
    method,
    signal:
      signal && AbortSignal.any
        ? AbortSignal.any([signal, AbortSignal.timeout(180000)])
        : signal,
    headers: {
      ...(path === '/shares/current' ? { 'X-Share-Snapshot': '1' } : {}),
      ...(token ? { Authorization: 'Bearer ' + token } : {}),
      ...(cached ? { 'If-None-Match': cached.tag } : {}),
      ...(key ? { 'X-Batch-Key': key } : {}),
      ...(binary ? {} : { 'Content-Type': 'application/json' }),
    },
    body: binary ? data : JSON.stringify(data),
  });
  if (cached && r.status === 304)
    return new Response(cached.blob, {
      headers: { 'Content-Length': String(cached.blob.size) },
    });
  if (!r.ok)
    throw new HttpError(
      r.status,
      path,
      (await r.text()) || '连接失败，请重新扫码',
    );
  return r;
}
const json = async (...args: Parameters<typeof request>) =>
  (await request(...args)).json();

type Info = {
  policy: 'media' | 'any';
  device_name: string;
  pin_pairing: boolean;
};
type Access = Info & {
  approved: boolean;
  upload: boolean;
  download: boolean;
  count: number;
  shares_version: number;
};
function sharesChanged(before: Access, after: Access) {
  return !after.approved || !after.download || before.count !== after.count ||
    before.shares_version !== after.shares_version;
}

type Plan = {
  id: string;
  done: boolean;
  count: number;
  files: { offset: number; id: string; skip: boolean }[];
};
type Item = { name: string; id: string; thumb: boolean; size: number };
const resource = (item: Item, kind = 'original') =>
  '/shares/current/files/' + item.id + '/' + kind;

function Photo({ item, report, onDemand }: {
  item: Item;
  report: (e: unknown) => void;
  onDemand: boolean;
}) {
  const [src, setSrc] = useState(''),
    [full, setFull] = useState('');
  const dialog = useRef<HTMLDialogElement>(null),
    button = useRef<HTMLButtonElement>(null);
  const image = /\.(jpe?g|png|webp|gif|bmp|avif|heic|heif)$/i.test(item.name);
  const ext = item.name
    .split('/')
    .pop()!
    .match(/\.([^.]+)$/)?.[1];
  const preview = useRef<AbortController | null>(null);

  useEffect(() => {
    if (!item.thumb && (onDemand || !image || item.size > 8 * MiB)) return;
    const controller = new AbortController();
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        observer.disconnect();
        request(
          resource(item, item.thumb ? 'thumb' : 'original'),
          'GET',
          undefined,
          controller.signal,
        )
          .then(async (r) => {
            const blob = await r.blob();
            if (controller.signal.aborted) return;
            const tag = r.headers.get('etag');
            if (!item.thumb && tag && blob.size === item.size)
              cachePreview(item.id, blob, tag, () => setSrc(''));
            setSrc(URL.createObjectURL(blob));
          })
          .catch((e) => {
            if (e instanceof HttpError && e.status === 403) report(e);
          });
      }
    });
    if (button.current) observer.observe(button.current);
    return () => {
      controller.abort();
      observer.disconnect();
    };
  }, [item.id, onDemand]);
  useEffect(() => () => {
    preview.current?.abort();
    originals.delete(item.id);
  }, [item.id]);
  useEffect(() => () => URL.revokeObjectURL(src), [src]);
  useEffect(() => () => URL.revokeObjectURL(full), [full]);

  async function open() {
    if (image && item.size > 16 * MiB) {
      report(new Error('原图超过 16 MB，请直接下载'));
      return;
    }
    dialog.current?.showModal();
    if (!image) return;
    if (!item.thumb && src) return;
    const controller = new AbortController();
    preview.current = controller;
    try {
      const response = await request(resource(item), 'GET', undefined, controller.signal);
      const blob = await response.blob();
      if (controller.signal.aborted) return;
      if (item.thumb) setFull(URL.createObjectURL(blob));
      else {
        const tag = response.headers.get('etag');
        if (tag && blob.size === item.size) cachePreview(item.id, blob, tag, () => setSrc(''));
        setSrc(URL.createObjectURL(blob));
      }
    } catch (e) {
      if (!controller.signal.aborted) {
        dialog.current?.close();
        report(e);
      }
    }
  }
  return (
    <>
      <button
        class="thumb"
        ref={button}
        disabled={!image && !src}
        onClick={open}
      >
        {src ? (
          <img src={src} alt={item.name} />
        ) : (
          <span class="badge">
            {ext?.slice(0, 8).toUpperCase() || '文件'}
            {onDemand && image && item.size <= 16 * MiB && <small>点按预览</small>}
          </span>
        )}
      </button>
      <dialog
        ref={dialog}
        onClose={() => {
          preview.current?.abort();
          setFull('');
        }}
      >
        {full || src ? (
          <img src={full || src} alt={item.name} />
        ) : (
          <p>加载中…</p>
        )}
        <button onClick={() => dialog.current?.close()}>关闭</button>
      </dialog>
    </>
  );
}

const zipLimit = 128 * MiB;

function zipNames(items: Item[]) {
  const used = new Set<string>();
  const fold = (s: string) => s.toLowerCase().normalize('NFC');
  for (const { name } of items) {
    const segments = name.split('/');
    if (
      segments.some(
        (s) =>
          !s ||
          s.startsWith('.') ||
          /[\\:\x00-\x1f]/.test(s) ||
          /[ .]$/.test(s),
      )
    )
      throw Error('文件路径不安全，请单独下载');
    for (let i = 1; i < segments.length; i++)
      used.add(fold(segments.slice(0, i).join('/')));
  }
  return items.map(({ name }) => {
    const dot = name.lastIndexOf('.');
    const end = dot > name.lastIndexOf('/') ? dot : name.length;
    let result = name;
    for (let n = 1; used.has(fold(result)) || result === '__proto__'; n++)
      result = name.slice(0, end) + ' (' + n + ')' + name.slice(end);
    used.add(fold(result));
    return result;
  });
}

function save(blob: Blob, name: string) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = name;
  a.click();
  holdSave(a.href, blob.size);
  return a.href;
}

// 浏览器可能延迟确认，切换页面或开始下一次下载时仍需保留待保存的链接。
const pendingSaves = new Map<string, number>();
function releaseSave(url: string) {
  URL.revokeObjectURL(url);
  pendingSaves.delete(url);
}

function holdSave(url: string, size: number) {
  pendingSaves.set(url, size);
  setTimeout(() => releaseSave(url), saveLifetime);
}

const saveLifetime = 5 * 60_000;
const pageSize = 48;
const smallLimit = 16 * MiB;

async function readOriginal(item: Item, signal: AbortSignal) {
  const response = await request(
    resource(item), 'GET', undefined, signal, undefined, originals.get(item.id),
  );
  if (Number(response.headers.get('content-length')) !== item.size)
    throw Error('文件大小已变化，请重新共享');
  const blob = await response.blob();
  signal.throwIfAborted();
  if (blob.size !== item.size) throw Error('文件不完整，请重新下载');
  return blob;
}

// 最多并行读取三个文件，按选择顺序交给浏览器或打包线程。
async function receive(
  group: Item[], signal: AbortSignal, inPage: boolean,
  consume: (item: Item, index: number, result: PromiseSettledResult<Blob | null>) => Promise<void>,
) {
  const pending: Promise<PromiseSettledResult<Blob | null>>[] = [];
  let next = 0;
  for (const [i, item] of group.entries()) {
    signal.throwIfAborted();
    while (next < group.length && pending.length < 3) {
      const file = group[next++];
      const reading = inPage || file.size <= smallLimit
        ? readOriginal(file, signal)
        : Promise.resolve(null);
      pending.push(reading.then(
        value => ({ status: 'fulfilled' as const, value }),
        reason => ({ status: 'rejected' as const, reason }),
      ));
    }
    const result = await pending.shift()!;
    signal.throwIfAborted();
    await consume(item, i, result);
  }
}

function App() {
  const [message, msg] = useState('正在配对…'),
    [info, setInfo] = useState<Info>(),
    [session, setSession] = useState(''),
    [access, setAccess] = useState<Access>(),
    [send, tab] = useState(true);
  const [plan, setPlan] = useState<Plan>(),
    [files, setFiles] = useState<File[]>([]),
    [items, setItems] = useState<Item[]>([]),
    [selected, select] = useState<string[]>([]);
  const [busy, setBusy] = useState(false),
    [failed, setFailed] = useState(false),
    [progress, setProgress] = useState(0);
  const abort = useRef<AbortController | null>(null);
  const activeDownload = useRef<AbortController | null>(null);
  const requests = useRef<Record<string, '待核对' | '未发起'>>({});
  const [page, setPage] = useState(0);
  const [resume, setResume] = useState<() => void>();
  const [saved, setSaved] = useState<{ url: string; name: string }>();
  useEffect(() => {
    if (!saved) return;
    const timer = setTimeout(() => setSaved(undefined), saveLifetime);
    return () => clearTimeout(timer);
  }, [saved]);
  useEffect(() => setSaved(undefined), [items, send]);
  const selectedIds = useMemo(() => new Set(selected), [selected]);
  const chosen = useMemo(() => items.filter(item => selectedIds.has(item.id)), [items, selectedIds]);
  const chosenSize = useMemo(() => chosen.reduce((sum, item) => sum + item.size, 0), [chosen]);
  const multiple = chosen.length > 1;
  const zipTooLarge = chosenSize > zipLimit;
  const listing = useRef<AbortController | null>(null);
  const statusId = useRef(0);
  const any = (access || info)?.policy === 'any';

  async function refresh() {
    listing.current?.abort();
    const controller = new AbortController();
    listing.current = controller;
    const timeout = setTimeout(() => controller.abort(), 15000);
    try {
      const list: Item[] = await json(
        '/shares/current',
        'GET',
        undefined,
        controller.signal,
      );
      if (controller.signal.aborted) return false;
      const ids = new Set(list.map((s) => s.id));
      select((old) => old.filter((id) => ids.has(id)));
      requests.current = Object.fromEntries(
        Object.entries(requests.current).filter(([id]) => ids.has(id)),
      );
      setItems(list);
      setPage(0);
    } catch (e) {
      if (controller.signal.aborted && listing.current === controller) msg('获取共享列表超时，正在重试');
      if (!controller.signal.aborted)
        msg(
          e instanceof HttpError && e.status === 403
            ? '文件列表已更新'
            : errorText(e),
        );
      return false;
    } finally {
      clearTimeout(timeout);
    }
    return true;
  }

  function report(e: unknown) {
    if (
      e instanceof HttpError &&
      e.status === 403 &&
      e.path.startsWith('/shares/')
    ) {
      msg('文件列表已更新');
      void refresh();
    } else msg(errorText(e));
  }

  function disconnect() {
    statusId.current++;
    token = '';
    sessionStorage.removeItem('token');
    sessionStorage.removeItem('code');
    abort.current?.abort();
    abort.current = null;
    listing.current?.abort();
    sessionStorage.removeItem('batchKey');
    for (const url of pendingSaves.keys()) releaseSave(url);
    setSession('');
    setAccess(undefined);
    setPlan(undefined);
    setFiles([]);
    setItems([]);
    requests.current = {};
    select([]);
    setBusy(false);
    setFailed(false);
    msg('连接已断开');
  }

  function stopDownload() {
    const controller = activeDownload.current;
    if (!controller || controller.signal.aborted) return;
    controller.abort();
    msg('共享已变更，本次接收已停止');
  }

  async function run(action: (signal: AbortSignal) => Promise<void>, kind?: 'download') {
    const controller = new AbortController();
    abort.current = controller;
    if (kind === 'download') activeDownload.current = controller;
    setBusy(true);
    setFailed(false);
    setProgress(0);
    const lock = await navigator.wakeLock?.request('screen').catch(() => null);
    try {
      controller.signal.throwIfAborted();
      await action(controller.signal);
    } catch (e) {
      if (controller === abort.current && !controller.signal.aborted) {
        setFailed(true);
        report(e);
        controller.abort();
      }
    } finally {
      if (activeDownload.current === controller) activeDownload.current = null;
      await lock?.release().catch(() => {});
      if (controller === abort.current) {
        abort.current = null;
        setBusy(false);
      }
    }
  }

  async function connect(
    credentials: { secret?: string; pin?: string; name: string },
    signal: AbortSignal,
  ) {
    const r = await json('/pair', 'POST', credentials, signal);
    sessionStorage.removeItem('batchKey');
    sessionStorage.token = token = r.token;
    sessionStorage.code = r.code;
    setSession(token);
  }

  useEffect(() => {
    void run(async (signal) => {
      const details: Info = await json('/info', 'GET', undefined, signal);
      setInfo(details);
      document.title =
        details.policy === 'any' ? 'PikaSync 快传' : 'PikaFolio 快传';
      if (secret) {
        await connect(
          {
            secret,
            name: localStorage.deviceName || navigator.userAgent.slice(0, 60),
          },
          signal,
        );
      } else if (token) {
        setSession(token);
      } else
        msg(
          details.pin_pairing
            ? '请输入电脑上显示的 6 位连接口令'
            : '请扫描电脑上的二维码连接',
        );
    });
  }, []);

  useEffect(() => {
    if (!session) return;
    let previous: Access | undefined;
    let timer: number;
    let pending: AbortController | undefined;
    msg('请在电脑上核对 ' + sessionStorage.code + ' 并允许连接');
    async function poll() {
      const id = ++statusId.current;
      pending = new AbortController();
      const timeout = setTimeout(() => pending?.abort(), 15000);
      try {
        const state: Access = await json(
          '/status',
          'GET',
          undefined,
          pending.signal,
        );
        if (id !== statusId.current) return;
        const changed = previous?.download && sharesChanged(previous, state);
        if (changed) stopDownload();
        if (!state.approved) return;
        if (!previous) {
          tab(state.upload);
          msg('已连接');
        }
        setAccess(state);
        if (state.download) {
          if (!previous?.download || changed) {
            if (!(await refresh())) return;
          }
        } else if (previous?.download) {
          listing.current?.abort();
          setItems([]);
          select([]);
          tab(true);
        }
        previous = state;
      } catch (e) {
        if (id !== statusId.current) return;
        if (e instanceof HttpError && e.status === 403) disconnect();
        else if (!previous) msg('等待电脑连接…');
      } finally {
        clearTimeout(timeout);
        if (id === statusId.current) timer = window.setTimeout(poll, 2000);
      }
    }
    void poll();
    return () => {
      statusId.current++;
      clearTimeout(timer);
      pending?.abort();
      listing.current?.abort();
    };
  }, [session]);

  async function discard() {
    const key = sessionStorage.batchKey;
    if (!key) return;
    await request(
      '/transfers/by-key/' + key,
      'DELETE',
      undefined,
      AbortSignal.timeout(15000),
    );
    if (sessionStorage.batchKey === key) sessionStorage.removeItem('batchKey');
  }

  function clear() {
    abort.current?.abort();
    void run(async (signal) => {
      await discard();
      signal.throwIfAborted();
      setPlan(undefined);
      setFiles([]);
      msg('已连接');
    });
  }

  async function hashAndCreate(
    list: File[],
    signal: AbortSignal,
  ): Promise<Plan> {
    if (list.length > 10000) throw Error('一次最多发送 10000 个文件');
    if (list.some((file) => !file.size))
      throw Error('不支持空文件，请重新选择');
    if (list.some((file) => file.size > 64 * 1024 * MiB))
      throw Error('单个文件不能超过 64 GiB');
    const entries = [];
    for (const file of list) {
      msg('准备中 · 校验文件 ' + (entries.length + 1) + ' / ' + list.length);
      const h = sha256.create();
      for (let i = 0; i < file.size; i += block) {
        signal.throwIfAborted();
        h.update(new Uint8Array(await file.slice(i, i + block).arrayBuffer()));
      }
      entries.push({
        name: file.webkitRelativePath || file.name,
        size: file.size,
        hash: bytesToHex(h.digest()),
      });
      setProgress(entries.length / list.length);
    }

    signal.throwIfAborted();
    sessionStorage.batchKey ||= bytesToHex(
      crypto.getRandomValues(new Uint8Array(16)),
    );
    const created: Plan = await json(
      '/transfers',
      'POST',
      entries,
      signal,
      sessionStorage.batchKey,
    );
    signal.throwIfAborted();
    setPlan(created);
    return created;
  }

  function prepare(list: File[]) {
    if (!list.length || busy) return;
    void run(async (signal) => {
      await discard();
      signal.throwIfAborted();
      setFiles(list);
      setPlan(undefined);
      const p = await hashAndCreate(list, signal);
      const total = list.reduce((n, f) => n + f.size, 0);
      const skipped = p.files.filter((s) => s.skip).length;
      const pending = p.files.length - skipped;
      msg(
        skipped > 0
          ? `已选 ${list.length} 个文件 · ${mb(total)} MB · 待传 ${pending} 个（已存在 ${skipped} 个）`
          : `已选 ${list.length} 个文件 · ${mb(total)} MB`,
      );
    });
  }
  function upload(list: File[], existing?: Plan) {
    void run(async (signal) => {
      let active: Plan | undefined;
      if (existing) {
        try {
          active = (await json(
            '/transfers/' + existing.id,
            'GET',
            undefined,
            signal,
          )) as Plan;
        } catch (e) {
          if (!(e instanceof HttpError && e.status === 404)) throw e;
        }
      }
      const current = active ?? (await hashAndCreate(list, signal));
      if (current.done) {
        msg('发送完成 · 新增 ' + current.count + ' 个文件');
        sessionStorage.removeItem('batchKey');
        setPlan(undefined);
        setFiles([]);
        return;
      }
      const url = '/transfers/' + current.id;
      const total = list.reduce((n, f) => n + f.size, 0);
      const skipped = current.files.filter((s) => s.skip).length;
      let cursor = 0,
        done = current.files.reduce((n, s) => n + s.offset, 0),
        finished = current.files.filter(
          (s, idx) => s.skip || s.offset >= list[idx].size,
        ).length;
      const updateStatus = () => {
        const ratio = total > 0 ? done / total : 1;
        setProgress(ratio);
        msg(
          `发送中 · ${finished}/${list.length} · ${Math.round(ratio * 100)}% (${mb(done)}/${mb(total)} MB)`,
        );
      };
      if (finished < list.length) {
        updateStatus();
        async function worker() {
          while (cursor < list.length) {
            const n = cursor++,
              file = list[n],
              slot = current.files[n];
            if (slot.skip || slot.offset >= file.size) continue;
            for (let i = slot.offset; i < file.size; i += block) {
              const blob = file.slice(i, i + block);
              for (let attempt = 0; ; attempt++) {
                signal.throwIfAborted();
                try {
                  await json(
                    url + '/files/' + slot.id + '/chunks/' + i / block,
                    'PUT',
                    blob,
                    signal,
                  );
                  break;
                } catch (e) {
                  if (
                    signal.aborted ||
                    attempt === 3 ||
                    (e instanceof HttpError && e.status < 500)
                  )
                    throw e;
                  await sleep(1000 * 2 ** attempt);
                }
              }
              signal.throwIfAborted();
              done += blob.size;
              updateStatus();
            }
            finished++;
            updateStatus();
          }
        }
        await Promise.all([worker(), worker()]);
      } else {
        setProgress(1);
      }
      msg('电脑正在校验文件…');
      const count = await json(url + '/complete', 'POST', undefined, signal);
      signal.throwIfAborted();
      msg(
        skipped > 0
          ? `发送完成 · 新增 ${count} 个文件（跳过 ${skipped} 个已存在）`
          : `发送完成 · 新增 ${count} 个文件`,
      );
      sessionStorage.removeItem('batchKey');
      setPlan(undefined);
      setFiles([]);
    });
  }

  async function waitForSpace(size: number, signal: AbortSignal) {
    let total = 0;
    for (const bytes of pendingSaves.values()) total += bytes;
    if (total + size <= 192 * MiB && pendingSaves.size < 256) return;
    msg('请先核对已下载的文件。继续后将释放之前的保存链接。');
    await new Promise<void>((resolve, reject) => {
      const cancel = () => reject(signal.reason);
      signal.addEventListener('abort', cancel, { once: true });
      setResume(() => () => {
        signal.removeEventListener('abort', cancel);
        resolve();
      });
    }).finally(() => setResume(undefined));
    signal.throwIfAborted();
    for (const url of pendingSaves.keys()) releaseSave(url);
    // 暂停时预读的文件可能已经撤回，不能只依赖定时轮询。
    await confirmShares(signal);
  }

  async function confirmShares(signal: AbortSignal) {
    let state: Access;
    try {
      state = await json('/status', 'GET', undefined, signal);
    } catch (error) {
      signal.throwIfAborted();
      if (error instanceof HttpError && error.status === 403) disconnect();
      throw Error('无法核对共享状态，本次接收已停止，请重试');
    }
    signal.throwIfAborted();
    if (!access || sharesChanged(access, state)) {
      listing.current?.abort();
      setItems([]);
      select([]);
      stopDownload();
      signal.throwIfAborted();
    }
  }

  async function downloadZip() {
    if (!multiple || zipTooLarge || busy) return;
    await run(async (signal) => {
      setSaved(undefined);
      const names = zipNames(chosen);
      await waitForSpace(chosenSize, signal);
      msg('正在接收并打包…');
      let worker: Worker | undefined;
      try {
        await receive(chosen, signal, true, async (item, i, result) => {
          if (result.status === 'rejected') throw result.reason;
          const file = result.value;
          signal.throwIfAborted();
          const last = i + 1 === chosen.length;
          const blob = await new Promise<Blob | null>((resolve, reject) => {
            const cancel = () => reject(signal.reason);
            signal.addEventListener('abort', cancel, { once: true });
            worker ??= new ArchiveWorker();
            worker.onerror = () => reject(Error('生成 ZIP 失败'));
            worker.onmessage = e => {
              signal.removeEventListener('abort', cancel);
              if (e.data === 'error') reject(Error('生成 ZIP 失败'));
              else resolve(e.data);
            };
            worker.postMessage({ name: names[i], file, last });
          });
          signal.throwIfAborted();
          setProgress((i + 1) / chosen.length);
          if (last && blob) {
            await confirmShares(signal);
            signal.throwIfAborted();
            const name = any ? 'PikaSync.zip' : 'PikaFolio.zip';
            setSaved({ url: save(blob, name), name });
            msg('已请求下载 ZIP，请在下载目录核对并解压');
          } else msg('已打包 ' + (i + 1) + ' / ' + chosen.length + ' · ' + item.name);
        });
      } catch (e) {
        signal.throwIfAborted();
        if (e instanceof HttpError && e.status === 403) void refresh();
        throw Error('打包失败，请重试或减少选择。' + errorText(e));
      } finally {
        worker?.terminate();
      }
    }, 'download');
  }

  async function downloadLarge(item: Item, signal: AbortSignal) {
    for (;;) {
      signal.throwIfAborted();
      try {
        const tag = await json('/shares/current/ticket/' + item.id, 'POST', undefined, signal);
        signal.throwIfAborted();
        const a = document.createElement('a');
        a.href = '/api/v1/download/' + tag;
        a.download = item.name.split('/').pop()!;
        a.click();
        return;
      } catch (e) {
        if (!(e instanceof HttpError && e.status === 429)) throw e;
        msg('请确认浏览器中等待下载的文件，稍后自动继续');
        await sleep(1000);
      }
    }
  }

  function download(group: Item[]) {
    void run(async (signal) => {
      setSaved(undefined);
      const single = group.length === 1;
      const retry = single && !!requests.current[group[0].id];
      // 新请求有结果后再更新状态，取消时仍可沿用原来的补下载方式。
      let missed = 0;
      msg('正在接收 · ' + group[0].name);
      let lastError = '';
      // 部分下载器会重复 GET，补下载时在可控大小内直接使用已授权的网页请求。
      const retryInPage = retry && group[0].size <= zipLimit;
      await receive(group, signal, retryInPage, async (item, i, result) => {
        // 恢复时校验的是整批共享，校验失败不能降级为单个文件漏下。
        if (result.status === 'fulfilled' && result.value) {
          await waitForSpace(result.value.size, signal);
          signal.throwIfAborted();
        }
        try {
          if (result.status === 'rejected') throw result.reason;
          if (result.value) {
            const blob = result.value;
            const name = item.name.split('/').pop()!;
            const url = save(blob, name);
            if (single) setSaved({ url, name });
          } else await downloadLarge(item, signal);
          requests.current[item.id] = '待核对';
        } catch (e) {
          signal.throwIfAborted();
          requests.current[item.id] = '未发起';
          if (single || (e instanceof HttpError && e.status === 403)) throw e;
          lastError = errorText(e);
          missed++;
        }
        setProgress((i + 1) / group.length);
        if (i + 1 < group.length)
          msg(`正在接收 ${i + 2} / ${group.length} · ${group[i + 1].name}`);
      });
      if (missed) {
        setFailed(true);
        msg(`${missed} 个下载未发起，请点“补下载”。其余文件请在浏览器中核对。${lastError}`);
      } else {
        msg(`已请求下载 ${group.length} 个文件，请在浏览器中核对`);
      }
    }, 'download');
  }

  return (
    <>
      <h1>
        {any ? 'PikaSync' : 'PikaFolio'} <span>快传</span>
      </h1>
      <p>
        {any ? (
          <>{info?.device_name} · 局域网明文连接 · 仅限私人 Wi-Fi 或个人热点</>
        ) : (
          '局域网明文连接 · 仅在私人 Wi-Fi 或个人热点使用'
        )}
      </p>
      <section aria-live="polite" class={failed ? 'status error' : 'status'}>
        <strong>{message}</strong>
        {saved && (
          <div class="progress-row">
            <a href={saved.url} download={saved.name}>再次保存</a>
            <small>{saved.name}</small>
          </div>
        )}
        {busy && access && (
          <div class="progress-row">
            {!resume && <progress value={progress} />}
            {resume && <button onClick={resume}>已核对，继续</button>}
            <button
              onClick={() => {
                if (send) clear();
                else {
                  abort.current?.abort();
                  msg('已取消');
                }
              }}
            >
              取消
            </button>
          </div>
        )}
      </section>
      {!session && info?.pin_pairing && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            const data = new FormData(e.currentTarget);
            const name = String(data.get('name')).trim();
            localStorage.deviceName = name;
            void run((signal) =>
              connect(
                { name: name || '网页设备', pin: String(data.get('pin')) },
                signal,
              ),
            );
          }}
        >
          <label>
            6 位连接口令
            <input
              name="pin"
              type="text"
              inputMode="numeric"
              pattern="[0-9]{6}"
              maxLength={6}
              required
              autoComplete="one-time-code"
              placeholder="000000"
            />
          </label>
          <label>
            设备名（可选）
            <input
              name="name"
              maxLength={60}
              placeholder="我的设备"
              defaultValue={localStorage.deviceName || ''}
            />
          </label>
          <button type="submit" disabled={busy} class="primary">
            连接
          </button>
        </form>
      )}
      {access && (
        <>
          {access.upload && access.download && (
            <nav>
              <button
                disabled={busy}
                class={send ? 'active' : ''}
                onClick={() => tab(true)}
              >
                {any ? '发送文件' : '发给电脑'}
              </button>
              <button
                disabled={busy}
                class={!send ? 'active' : ''}
                onClick={() => tab(false)}
              >
                {any ? '接收文件' : '接收照片'}
              </button>
            </nav>
          )}
          {send ? (
            <section
              onDragOver={(e) => {
                if (any) e.preventDefault();
              }}
              onDrop={(e) => {
                if (!any) return;
                e.preventDefault();
                if (e.dataTransfer) prepare(Array.from(e.dataTransfer.files));
              }}
            >
              {(any ? ['选择文件'] : ['选择照片', '从文件选择 RAW / 原片']).map(
                (text, i) => (
                  <label class={busy ? 'picker disabled' : 'picker'} key={text}>
                    {text}
                    {any && <small>或拖拽多个文件到这里</small>}
                    <input
                      disabled={busy}
                      type="file"
                      multiple
                      accept={any || i ? undefined : 'image/*,video/quicktime'}
                      onChange={(e) => {
                        const input = e.currentTarget;
                        if (input.files?.length)
                          prepare(Array.from(input.files));
                        input.value = '';
                      }}
                    />
                  </label>
                ),
              )}
              {any && files.length > 0 && (
                <ul>
                  {files.map((f, i) => (
                    <li key={i}>
                      <span>{f.webkitRelativePath || f.name}</span>
                      <small>{sizeText(f.size)}</small>
                    </li>
                  ))}
                </ul>
              )}
              <small>
                {any
                  ? '请保持页面打开。中断后可直接点击重试续传。'
                  : '请保持页面打开。系统相册可能转换原片，未选中配套 MOV 时只传静态照片。中断后可直接点击重试续传。'}
              </small>
              <div class="actions">
                <button
                  class="primary"
                  disabled={busy || !files.length || (!plan && !failed)}
                  onClick={() => upload(files, plan)}
                >
                  {!busy && failed && files.length > 0
                    ? '重试发送'
                    : any
                      ? '开始发送'
                      : '发送照片'}
                </button>
                {!busy && files.length > 0 && (
                  <button onClick={clear}>清除</button>
                )}
              </div>
            </section>
          ) : (
            <>
              <p id="download-help">
                {multiple
                  ? '浏览器可能逐个要求确认。打包成 ZIP 只发起一次下载，解压后即可获得原文件。'
                  : any
                    ? '多选可打包下载。请在下载目录核对文件，缺少哪份就点对应的“补下载”。'
                    : '请按浏览器提示保存到相册。多选可打包下载。'}
              </p>
              {any && !items.length && <p>等待电脑共享文件</p>}
              <div class="actions">
                <button
                  class="primary"
                  disabled={busy || !selected.length}
                  onClick={() => download(chosen)}
                >
                  {multiple ? '逐个下载' : '下载所选'} · {chosen.length}
                </button>
                {items.length > 0 && (
                  <button
                    disabled={busy}
                    onClick={() =>
                      select(
                        selected.length === items.length
                          ? []
                          : items.map((i) => i.id),
                      )
                    }
                  >
                    {selected.length === items.length ? '取消全选' : '全选'}
                  </button>
                )}
              </div>
              {multiple && (
                <div class="zip-choice">
                  <button
                    disabled={busy || zipTooLarge}
                    aria-describedby={zipTooLarge ? 'zip-limit' : 'download-help'}
                    onClick={downloadZip}
                  >
                    打包下载 ZIP
                  </button>
                  {zipTooLarge && (
                    <small id="zip-limit">所选文件超过 128 MiB，请减少选择或逐个下载。</small>
                  )}
                </div>
              )}
              {items.length > pageSize && (
                <nav class="pages" aria-label="共享文件分页">
                  <button disabled={page === 0} onClick={() => setPage(page - 1)}>上一页</button>
                  <small>{page + 1} / {Math.ceil(items.length / pageSize)} 页</small>
                  <button disabled={(page + 1) * pageSize >= items.length}
                    onClick={() => setPage(page + 1)}>下一页</button>
                </nav>
              )}
              <div class="grid">
                {items.slice(page * pageSize, (page + 1) * pageSize).map((item) => (
                  <article key={item.id}>
                    <Photo item={item} report={report} onDemand={any} />
                    <label>
                      <input
                        type="checkbox"
                        checked={selectedIds.has(item.id)}
                        onChange={(e) =>
                          select(
                            e.currentTarget.checked
                              ? [...selected, item.id]
                              : selected.filter((id) => id !== item.id),
                          )
                        }
                      />
                      {item.name}
                    </label>
                    <small class="size">
                      {sizeText(item.size)}
                      {requests.current[item.id] && (
                        <span class={requests.current[item.id] === '未发起' ? 'missed' : ''}>
                          {requests.current[item.id]}
                        </span>
                      )}
                    </small>
                    <button
                      class="dl"
                      disabled={busy}
                      onClick={() => download([item])}
                    >
                      {requests.current[item.id] ? '补下载' : '下载'}
                    </button>
                  </article>
                ))}
              </div>
            </>
          )}
        </>
      )}
    </>
  );
}
render(<App />, document.querySelector('main')!);
