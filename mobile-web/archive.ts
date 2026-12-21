import { Zip, ZipPassThrough } from 'fflate';

// 逐个处理文件，避免在主线程同时保留原始数组和整份 ZIP 的副本。
const parts: Blob[] = [];
const archive = new Zip((error, chunk, final) => {
  if (error) throw error;
  parts.push(new Blob([chunk as Uint8Array<ArrayBuffer>]));
  if (final) postMessage(new Blob(parts, { type: 'application/zip' }));
});

onmessage = async ({ data }: MessageEvent<{ name: string; file: Blob; last: boolean }>) => {
  try {
    const entry = new ZipPassThrough(data.name);
    archive.add(entry);
    const block = 2 * 1024 * 1024;
    for (let start = 0; start < data.file.size; start += block) {
      const bytes = await data.file.slice(start, start + block).arrayBuffer();
      entry.push(new Uint8Array(bytes), start + block >= data.file.size);
    }
    if (data.last) archive.end();
    else postMessage(null);
  } catch {
    postMessage('error');
  }
};
