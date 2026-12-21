import { render } from 'preact';
import { useCallback, useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { api, listenForDrops, type Destination, type Service, type State } from './api';
import { Files, type Actions, type Run } from './files';
import {
  formatFingerprint,
  isValidFingerprint,
  normalizeFingerprint,
} from './fingerprint';
import { Icon } from './icons';
import { UpdateModals, VersionButton, useUpdater, type UpdaterController } from './update-ui';
import './style.css';

type Panel = Actions & { state: State };

function Copy({ value, label }: { value: string; label: string }) {
  const [result, setResult] = useState('');
  useEffect(() => {
    if (!result) return;
    const timer = window.setTimeout(() => setResult(''), 1800);
    return () => clearTimeout(timer);
  }, [result]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(value);
      setResult('已复制');
    } catch {
      const field = document.createElement('textarea');
      field.className = 'clipboard';
      field.value = value;
      document.body.append(field);
      field.select();
      try {
        setResult(document.execCommand('copy') ? '已复制' : '请手动复制');
      } finally {
        field.remove();
      }
    }
  }
  return <span class="copy">
    <code>{value || '—'}</code>
    <button class="plain compact" aria-label={'复制' + label} title={'复制' + label}
      disabled={!value} onClick={copy}><Icon name={result === '已复制' ? 'check' : 'copy'} /></button>
    {result && <small role="status">{result}</small>}
  </span>;
}

function Header({ state, run, busy, updater }: Panel & { updater: UpdaterController }) {
  const [draft, setDraft] = useState<string | null>(null);
  const { config, interfaces, service } = state;
  const selected = interfaces.includes(config.last_ip || '') ? config.last_ip! : '';
  const name = draft ?? config.device_name;
  return <header>
    <div class="brand">
      <img src={new URL('./logo.svg', import.meta.url).href} width="36" height="36" alt=""/>
      <h1>PikaSync <span>局域网快传</span></h1>
      <VersionButton updater={updater}/>
    </div>
    <form onSubmit={event => {
      event.preventDefault();
      void run(async () => { await api.configure({ deviceName: name }); setDraft(null); });
    }}>
      <label>设备名<input value={name} maxLength={60} onInput={e => setDraft(e.currentTarget.value)} /></label>
      <button disabled={!!busy || !name.trim() || name === config.device_name}>保存</button>
    </form>
    <div class="network">
      <label>网卡<select value={selected} disabled={!!busy || !interfaces.length}
        onChange={e => { const ip = e.currentTarget.value; void run(() => api.configure({ ip })); }}>
        {!selected && <option value="">无可用网卡</option>}
        {interfaces.map(ip => <option key={ip} value={ip}>{ip}</option>)}
      </select></label>
      <button class="compact" title="刷新网卡" aria-label="刷新网卡" disabled={!!busy}
        onClick={() => run(api.refresh)}><Icon name="refresh" /></button>
    </div>
    <span class={'lamp' + (service ? ' online' : '')}><i/>{service ? '服务在线' : '未启动'}</span>
    <div class="receive">
      <Icon name="folder" size={17} />接收目录
      <span class="ellipsis" title={config.receive_dir}>{config.receive_dir}</span>
      <button class="plain" disabled={!!busy} onClick={() => run(api.changeDir)}>更改目录</button>
      <button class="plain" disabled={!!busy} onClick={() => run(api.openDir)}>打开目录</button>
    </div>
  </header>;
}

function Pair({ service: s, run, busy }: Actions & { service: Service }) {
  const pending = !!s.code && !s.approved;
  const outbound = s.sending || s.outgoing;
  return <div class={'pair' + (pending ? ' pending' : '')} role="status">
    <div class="round"><Icon name={pending ? 'lock' : outbound || s.secure ? 'computer' : 'phone'} size={32}/></div>
    <h3>{pending ? '有设备申请连接' : s.sending ? '正在电脑直连' : s.outgoing ? '已与电脑配对' : '已连接'}</h3>
    <strong class="device" dir="auto">{outbound ? s.outgoing_address : s.name}</strong>
    {pending ? <>
      <p>请核对两端的 6 位确认短码</p>
      <code class="digits">{s.code}</code>
      <div class="pair-actions">
        {!s.secure && <button class="primary" disabled={!!busy} onClick={() => run(() => api.approve(s.code, true))}>允许双向互传</button>}
        <button class={s.secure ? 'primary' : ''} disabled={!!busy} onClick={() => run(() => api.approve(s.code, false))}>仅接收</button>
        <button class="danger" disabled={!!busy} onClick={() => run(() => api.reject(s.code))}>拒绝</button>
      </div>
    </> : <>
      <p>{outbound ? s.message : s.download ? '双向互传 · 可下载手机共享区的文件' : '仅接收 · 对方无法下载本机文件'}</p>
      <button class="danger" disabled={!!busy} onClick={() => run(api.disconnect)}>断开连接</button>
    </>}
  </div>;
}

function Phone({ state, run, busy }: Panel) {
  const s = state.service;
  const qr = useMemo(() => s?.qr ? 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(s.qr) : '', [s?.qr]);
  return <section class="card phone">
    <h2><Icon name="phone" size={21}/>手机 / iPad / 浏览器连接</h2>
    {!s ? <div class="pair"><Icon name="wifi" size={34}/><p>{state.issue}</p>
      <button disabled={!!busy} onClick={() => run(api.refresh)}>刷新网卡并重试</button>
    </div> : s.code || s.sending || s.outgoing ? <Pair service={s} run={run} busy={busy}/> :
      <div class="invite">
        <p>连接同一网络，使用相机扫码</p>
        <div class="qr">
          {qr ? <img src={qr} alt="扫码连接 PikaSync"/> :
            <div><Icon name="qr" size={42}/><p>二维码和口令已失效</p>
              <button class="primary" disabled={!!busy} onClick={() => run(api.rotate)}>重新生成</button>
            </div>}
        </div>
        <p>或在浏览器打开以下地址，输入连接口令</p>
        <Copy value={s.url} label="网址"/>
        <div class="pin">
          <div><span>连接口令 <b>PIN</b></span><code class="digits">{s.pin || '------'}</code></div>
          <div class="countdown"><span>{s.seconds ? s.seconds + ' 秒后失效' : '已过期'}</span>
            <button class="plain" disabled={!!busy} onClick={() => run(api.rotate)}><Icon name="refresh" size={14}/>刷新</button>
          </div>
        </div>
      </div>}
    {s?.port_fallback && <div class="notice">53317 端口被占用，已改用临时端口。请更新主屏快捷方式。</div>}
    <small class="safety"><Icon name="wifi"/>网页使用 HTTP，仅限私人 Wi-Fi 或个人热点</small>
  </section>;
}

function Computer({ state, run, busy, hover }: Panel & { hover: Destination | null }) {
  const [address, setAddress] = useState('');
  const [fingerprint, setFingerprint] = useState('');
  const s = state.service;
  const peers = s?.peer_list || [];
  const valid = !!s && !!address.trim() && isValidFingerprint(fingerprint) && state.counts.computer > 0;
  const handoff = !!s?.code;
  return <section class="computer" data-zone="computer">
    <h2><Icon name="computer" size={21}/>电脑直连 <small class="badge"><Icon name="lock" size={13}/>TLS 加密</small></h2>
    <div class="local">
      <div>本机地址 <Copy value={s?.address || ''} label="本机地址"/></div>
      <div>本机指纹 <Copy value={s ? formatFingerprint(s.fingerprint) : ''} label="本机指纹"/></div>
    </div>
    <div class="peers">
      <span>附近电脑</span>
      <div>{!peers.length ? <small>{s ? '暂未发现，可手动输入对方地址' : '服务启动后自动发现'}</small> :
        peers.map(peer => <button key={peer.address} class={address === peer.address ? 'selected' : ''}
          onClick={() => { setAddress(peer.address); if (peer.address !== address) setFingerprint(''); }}>
          <bdi>{peer.name}</bdi> <code>{peer.address}</code>
        </button>)}</div>
    </div>
    <div class="target">
      <label>目标地址<input autoCapitalize="off" spellcheck={false} placeholder="192.168.1.9:53317"
        value={address} onInput={e => setAddress(e.currentTarget.value)}/></label>
      <label>对方指纹<input autoCapitalize="characters" spellcheck={false} placeholder="ABCD-EF12-3456"
        value={formatFingerprint(fingerprint)} onInput={e => setFingerprint(normalizeFingerprint(e.currentTarget.value))}/></label>
    </div>
    {fingerprint && !/^[A-F0-9]{1,12}$/.test(fingerprint) &&
      <p class="notice" role="alert">对方指纹应为 12 位，仅限 0–9 和 A–F。</p>}
    <Files area="computer" list={state.lists.computer} hover={hover} run={run} busy={busy}/>
    {handoff && <p class="notice">一次只能连接一台设备。发送前会断开与 <bdi>{s.name}</bdi> 的连接。</p>}
    <button class="primary send" disabled={!valid || !!busy || s?.sending}
      onClick={() => run(() => api.send(address.trim(), normalizeFingerprint(fingerprint), s?.code || undefined))}>
      <Icon name="send"/>{s?.sending ? '正在发送…' : handoff ? '断开当前连接并发送' : '发送待发文件到该电脑'}
    </button>
  </section>;
}

function Footer({ state: { service: s }, run, busy }: Panel) {
  const [done, total] = s?.progress || [0, 0];
  const percent = total ? Math.min(100, Math.floor(done * 100 / total)) : 0;
  const history = s?.history || [];
  return <footer class="card">
    <div class="transfer">
      <strong>传输进度</strong>
      <progress value={percent} max="100" aria-label="传输进度"/>
      <code>{percent}%</code>
      <span class="ellipsis" title={s?.message}>{s?.message || '等待传输'}</span>
      <small>{(done / 1048576).toFixed(1)} / {(total / 1048576).toFixed(1)} MB</small>
    </div>
    <div class="recent">
      <strong><Icon name="history" size={16}/>最近记录</strong>
      {!history.length ? <small>暂无传输记录</small> :
        <ul aria-label="最近记录">{history.map((line, i) => <li key={i}>{line}</li>)}</ul>}
      <button class="plain" disabled={!!busy} onClick={() => run(api.openDir)}><Icon name="folder"/>打开目录</button>
    </div>
  </footer>;
}

function App() {
  const updater = useUpdater();
  const [state, setState] = useState<State>();
  const [error, setError] = useState('');
  const [offline, setOffline] = useState('');
  const [busy, setBusy] = useState('');
  const [hover, setHover] = useState<Destination | null>(null);
  const last = useRef<State | undefined>(undefined);
  const polling = useRef(false);
  const acting = useRef(false);
  const poll = useCallback(async () => {
    if (polling.current) return;
    polling.current = true;
    try {
      last.current = await api.state(last.current);
      setState(last.current);
      setOffline('');
    } catch (reason) {
      setOffline(String(reason));
    } finally {
      polling.current = false;
    }
  }, []);
  const run: Run = useCallback(async (task: () => Promise<void>, label = 'action') => {
    if (acting.current) {
      setError('上一次操作尚未完成，请稍后重试。');
      return;
    }
    acting.current = true;
    setBusy(label);
    setError('');
    try {
      await task();
    } catch (reason) {
      setError(String(reason));
    } finally {
      await poll();
      setBusy('');
      acting.current = false;
    }
  }, [poll]);

  useEffect(() => {
    void poll();
    const timer = window.setInterval(poll, 500);
    const listener = listenForDrops(setHover, (area, selection) => void run(() => api.add(area, selection), area));
    listener.catch(reason => setError('无法启用原生拖放，请使用选择按钮。' + String(reason)));
    return () => {
      clearInterval(timer);
      void listener.then(unlisten => unlisten(), () => {});
    };
  }, [poll, run]);

  const actions = { run, busy };
  if (!state) return <main class="loading">
    <p>{offline || '正在启动 PikaSync…'}</p>
    {offline && <button onClick={poll}>重试</button>}
  </main>;
  return <main>
    <Header state={state} updater={updater} {...actions}/>
    {(error || offline) && <div class="error" role="alert">
      <span>{offline || error}</span>
      {offline ? <button onClick={poll}>重试</button> :
        <button class="plain compact" aria-label="关闭提示" onClick={() => setError('')}><Icon name="close"/></button>}
    </div>}
    <div class="columns">
      <Phone state={state} {...actions}/>
      <div class="card right">
        <section data-zone="phone">
          <h2><Icon name="share" size={20}/>手机 / Web 共享 <small>已授权的设备可下载</small></h2>
          <Files area="phone" list={state.lists.phone} hover={hover} {...actions}/>
        </section>
        <Computer state={state} hover={hover} {...actions}/>
      </div>
    </div>
    <Footer state={state} {...actions}/>
    <UpdateModals updater={updater}/>
  </main>;
}

render(<App/>, document.getElementById('app')!);
